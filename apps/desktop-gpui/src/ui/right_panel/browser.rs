//! The Browser surface (`components/preview/*`): a server preview session per tab
//! (`openPreviewSession.ts`, `usePreviewSession.ts`, `usePreviewBridge.ts`), shown in a platform
//! web view (`webview`) the way Electron's host shows a `<webview>` guest. The store keeps the
//! server's sessions, each tab's live page and the recent URLs; `view` draws a tab.

mod view;

pub use view::{BrowserView, Project};

use super::webview::{Page, PageCommand, PageEvent, PageId, PageOptions, WebViews};
use crate::model::browser::{
    self as model, Applied, History, NavStatus, Profile, Snapshot, ThreadSessions,
};
use crate::model::right_panel::Surface;
use crate::state::{Route, Stores};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// A tab: its thread and the server's tab id.
pub type TabKey = (String, String);

const EVENTS_STREAM: &str = "preview-events";
const SERVERS_STREAM: &str = "preview-servers";

/// What a tab's page last said (`DesktopPreviewTabState`).
#[derive(Default)]
pub struct PageState {
    pub page: Option<Page>,
    /// Where a page made after this frame starts.
    pending_url: Option<String>,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
    pub failed: Option<NavStatus>,
    pub zoom: f64,
    pub zoomed_at: Option<Instant>,
    pub favicon: Option<(String, Arc<Image>)>,
    pub find: Option<(u32, u32)>,
    pub color_scheme: &'static str,
    pub profile_id: String,
    last_report: Option<Value>,
}

impl PageState {
    /// `previewNavStatus`: the page's own state once it has one, else the server's.
    pub fn nav_status(&self, snapshot: Option<&Snapshot>) -> NavStatus {
        if let Some(failed) = &self.failed {
            return failed.clone();
        }
        if self.page.is_some() && !self.url.is_empty() && self.url != "about:blank" {
            let (url, title) = (self.url.clone(), self.title.clone());
            return if self.loading {
                NavStatus::Loading { url, title }
            } else {
                NavStatus::Success { url, title }
            };
        }
        snapshot.map(|s| s.nav_status.clone()).unwrap_or_default()
    }
}

pub enum BrowserEvent {
    /// A chord a focused page forwarded, for the window's key bindings.
    Shortcut(TabKey, String),
    /// A page took the keyboard; the app's own focus steps aside.
    PageFocused(TabKey),
    /// The page left GPUI content uncovered; the window draws it again.
    Exposed,
}

pub struct BrowserStore {
    stores: Stores,
    webviews: WebViews,
    pages: HashMap<TabKey, PageState>,
    ids: HashMap<PageId, TabKey>,
    threads: HashMap<String, ThreadSessions>,
    listing: HashSet<String>,
    events_revision: Option<(String, u64)>,
    pub history: History,
    /// The tab whose page shows; every other page is off screen.
    shown: Option<TabKey>,
    /// A menu or dialog over the panel, which a page in a child window would cover.
    pub covered: bool,
    covering: HashSet<&'static str>,
    servers_wanted: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BrowserEvent> for BrowserStore {}

pub(super) struct Global_(pub(super) Entity<BrowserStore>);
impl Global for Global_ {}

/// The app's one browser store, made on first use.
pub fn store(cx: &mut App) -> Entity<BrowserStore> {
    if let Some(global) = cx.try_global::<Global_>() {
        return global.0.clone();
    }
    let store = cx.new(BrowserStore::new);
    cx.set_global(Global_(store.clone()));
    store
}

fn history_path() -> Option<PathBuf> {
    let dir = match std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => dirs::config_dir()?.join("t3code-gpui"),
    };
    Some(dir.join("browser-history.json"))
}

/// Where a profile keeps its cookies and storage, as Electron keeps a partition per profile.
fn profile_dir(profile: &str) -> Option<PathBuf> {
    let safe: String = profile
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    Some(
        dirs::data_dir()?
            .join("t3code-gpui")
            .join("browser-profiles")
            .join(safe),
    )
}

impl BrowserStore {
    fn new(cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let (webviews, events) = WebViews::new();
        cx.spawn(async move |this, cx| {
            while let Ok((id, event)) = events.recv().await {
                if this
                    .update(cx, |this, cx| this.page_event(id, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        stores.client.subscribe(EVENTS_STREAM, "subscribePreviewEvents", json!({}));
        let history = history_path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let subscriptions = vec![cx.observe(&stores.streams, |this, _, cx| this.streams_changed(cx))];
        Self {
            stores,
            webviews,
            pages: HashMap::new(),
            ids: HashMap::new(),
            threads: HashMap::new(),
            listing: HashSet::new(),
            events_revision: None,
            history,
            shown: None,
            covered: false,
            covering: HashSet::new(),
            servers_wanted: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn snapshot(&self, key: &TabKey) -> Option<&Snapshot> {
        self.threads.get(&key.0)?.sessions.get(&key.1)
    }

    pub fn page(&self, key: &TabKey) -> Option<&PageState> {
        self.pages.get(key)
    }

    pub fn page_error(&self) -> Option<&str> {
        self.webviews.error().or(WebViews::unavailable())
    }

    /// The tab's title and icon in the tab strip (`surfaceTitle`, `PreviewFavicon`).
    pub fn tab_title(&self, key: &TabKey) -> String {
        let status = self
            .pages
            .get(key)
            .map(|page| page.nav_status(self.snapshot(key)))
            .or_else(|| self.snapshot(key).map(|s| s.nav_status.clone()))
            .unwrap_or_default();
        model::tab_title(&status)
    }

    /// The page and profile a closed tab reopens with (`PreviewSessionSnapshot`'s `navStatus`).
    pub fn reopen_target(&self, key: &TabKey) -> (Option<String>, Option<String>) {
        let status = self
            .pages
            .get(key)
            .map(|page| page.nav_status(self.snapshot(key)))
            .or_else(|| self.snapshot(key).map(|s| s.nav_status.clone()))
            .unwrap_or_default();
        let profile = self
            .pages
            .get(key)
            .map(|page| page.profile_id.clone())
            .filter(|id| !id.is_empty())
            .or_else(|| self.snapshot(key).and_then(|s| s.profile_id.clone()));
        (status.url().map(str::to_owned), profile)
    }

    pub fn tab_icon(&self, key: &TabKey) -> Option<Arc<Image>> {
        let page = self.pages.get(key)?;
        let (origin, image) = page.favicon.as_ref()?;
        (origin_of(&page.url).as_deref() == Some(origin.as_str())).then(|| image.clone())
    }

    /// `usePreviewSession`: the thread's sessions, listed once and then kept by events.
    pub fn watch_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if self.threads.get(thread_id).is_some_and(|t| t.loaded) || !self.listing.insert(thread_id.into()) {
            return;
        }
        let reply = self
            .stores
            .client
            .call_with_reply("preview.list", json!({"threadId": thread_id}));
        let thread_id = thread_id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.listing.remove(&thread_id);
                if let Ok(Ok(list)) = result {
                    this.threads.entry(thread_id).or_default().reconcile(&list);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn streams_changed(&mut self, cx: &mut Context<Self>) {
        let Some(event) = self.stores.streams.read(cx).items.get(EVENTS_STREAM).cloned() else {
            return;
        };
        let revision = (
            event.get("serverEpoch").and_then(Value::as_str).unwrap_or_default().to_owned(),
            event.get("revision").and_then(Value::as_u64).unwrap_or(0),
        );
        if self.events_revision.as_ref() == Some(&revision) {
            return;
        }
        self.events_revision = Some(revision);
        let Some(thread_id) = event.get("threadId").and_then(Value::as_str) else {
            return;
        };
        let thread_id = thread_id.to_owned();
        let applied = self.threads.entry(thread_id.clone()).or_default().apply(&event);
        match applied {
            Applied::Ignored => return,
            Applied::Changed => {}
            Applied::Relist => {
                if let Some(thread) = self.threads.get_mut(&thread_id) {
                    thread.loaded = false;
                }
                self.watch_thread(&thread_id, cx);
            }
            // An agent (or another window) closed the tab: it goes from the panel too.
            Applied::Closed(tab_id) => {
                self.drop_page(&(thread_id.clone(), tab_id.clone()));
                let surface = Surface::Browser {
                    tab_id: Some(tab_id),
                };
                super::update(&self.stores, &thread_id, cx, |panel| {
                    panel.close(&[surface.id()])
                });
            }
        }
        cx.notify();
    }

    /// Keeps the local servers list subscribed while an empty state shows it.
    pub fn want_servers(&mut self, configured: &[String], cx: &mut Context<Self>) {
        if self.servers_wanted {
            return;
        }
        self.servers_wanted = true;
        let payload = if configured.is_empty() {
            json!({})
        } else {
            json!({"configuredUrls": configured.iter().take(32).collect::<Vec<_>>()})
        };
        self.stores
            .client
            .subscribe(SERVERS_STREAM, "subscribeDiscoveredLocalServers", payload);
        let _ = cx;
    }

    pub fn servers(&self, configured: &[String], cx: &App) -> Vec<model::LocalServer> {
        model::local_servers(self.stores.streams.read(cx).items.get(SERVERS_STREAM), configured)
    }

    /// The profiles Settings lists, and the default a new tab opens in.
    pub fn profiles(&self, cx: &App) -> (Vec<Profile>, String) {
        let prefs = &self.stores.prefs.read(cx).prefs;
        let user = prefs.client.get("browserProfiles");
        let profiles = model::profiles(user);
        let chosen = prefs.client.get("browserDefaultProfileId").and_then(Value::as_str);
        let default = model::default_profile_id(&profiles, chosen);
        (profiles, default)
    }

    pub fn search_template(&self, cx: &App) -> String {
        let prefs = &self.stores.prefs.read(cx).prefs;
        let text = |key: &str| {
            prefs
                .client
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        model::search_template(&text("browserSearchEngine"), &text("browserCustomSearchUrl"))
    }

    fn default_zoom(&self, cx: &App) -> f64 {
        self.stores
            .prefs
            .read(cx)
            .prefs
            .client
            .get("browserDefaultZoomFactor")
            .and_then(Value::as_f64)
            .map_or(1.0, model::snap_zoom)
    }

    /// The tab's page, made with `window` the first time it is needed.
    pub fn ensure_page(&mut self, key: &TabKey, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = self.default_zoom(cx);
        let snapshot_url = self
            .snapshot(key)
            .and_then(|s| s.nav_status.url().map(str::to_owned));
        let profile = self
            .snapshot(key)
            .and_then(|s| s.profile_id.clone())
            .unwrap_or_else(|| self.profiles(cx).1);
        let state = self.pages.entry(key.clone()).or_insert_with(|| PageState {
            zoom,
            color_scheme: "system",
            profile_id: profile.clone(),
            ..Default::default()
        });
        if state.page.is_some() {
            return;
        }
        let Some(url) = state.pending_url.clone().or(snapshot_url) else {
            return;
        };
        if self.webviews.error().is_some() || WebViews::unavailable().is_some() {
            return;
        }
        let incognito = state.profile_id == "incognito";
        let options = PageOptions {
            url: Some(url.clone()),
            data_dir: (!incognito).then(|| profile_dir(&state.profile_id)).flatten(),
            incognito,
            zoom: state.zoom,
        };
        let Some(page) = self.webviews.create(options, window, cx) else {
            cx.notify();
            return;
        };
        self.ids.insert(page.id(), key.clone());
        let state = self.pages.get_mut(key).expect("inserted above");
        state.pending_url = None;
        state.url = url;
        state.loading = true;
        state.page = Some(page);
        cx.notify();
    }

    /// `previewBridge.navigate`, or a new page at `url` once the tab shows.
    pub fn navigate(&mut self, key: &TabKey, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = self.default_zoom(cx);
        let default_profile = self.profiles(cx).1;
        let profile = self
            .snapshot(key)
            .and_then(|s| s.profile_id.clone())
            .unwrap_or(default_profile);
        let state = self.pages.entry(key.clone()).or_insert_with(|| PageState {
            zoom,
            color_scheme: "system",
            profile_id: profile,
            ..Default::default()
        });
        state.failed = None;
        state.find = None;
        if let Some(page) = &state.page {
            state.url = url.clone();
            state.loading = true;
            page.send(PageCommand::Navigate(url));
            page.focus(window, cx);
        } else {
            state.pending_url = Some(url);
            self.ensure_page(key, window, cx);
            if let Some(page) = self.pages.get(key).and_then(|s| s.page.clone()) {
                page.focus(window, cx);
            }
        }
        self.report(key, cx);
        cx.notify();
    }

    pub fn command(&mut self, key: &TabKey, command: PageCommand, cx: &mut Context<Self>) {
        let Some(state) = self.pages.get_mut(key) else {
            return;
        };
        match &command {
            PageCommand::Zoom(factor) => {
                state.zoom = *factor;
                state.zoomed_at = Some(Instant::now());
            }
            PageCommand::Reload | PageCommand::HardReload => state.failed = None,
            PageCommand::StopFind => state.find = None,
            PageCommand::ColorScheme(dark) => {
                state.color_scheme = match dark {
                    None => "system",
                    Some(true) => "dark",
                    Some(false) => "light",
                };
            }
            _ => {}
        }
        if let Some(page) = &state.page {
            page.send(command);
        }
        cx.notify();
    }

    /// `historyStore.recordVisit`, except for incognito tabs.
    pub fn record_visit(&mut self, key: &TabKey, project: &str, url: &str, cx: &mut Context<Self>) {
        let incognito = self.pages.get(key).is_some_and(|p| p.profile_id == "incognito")
            || self.snapshot(key).and_then(|s| s.profile_id.as_deref()) == Some("incognito");
        if incognito || project.is_empty() {
            return;
        }
        self.history.record(project, url, chrono::Utc::now().timestamp_millis());
        self.save_history();
        cx.notify();
    }

    pub fn remove_recent(&mut self, project: &str, url: &str, cx: &mut Context<Self>) {
        self.history.remove(project, url);
        self.save_history();
        cx.notify();
    }

    fn save_history(&self) {
        if let Some(path) = history_path() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(bytes) = serde_json::to_vec(&self.history) {
                let _ = std::fs::write(path, bytes);
            }
        }
    }

    /// Hides every page but `shown`'s, as Electron parks guests that aren't on screen.
    pub fn show_only(&mut self, shown: Option<TabKey>) {
        let shown = shown.filter(|_| !self.covered);
        if self.shown == shown && shown.is_some() {
            return;
        }
        for (key, state) in &self.pages {
            if Some(key) != shown.as_ref()
                && let Some(page) = &state.page
            {
                page.hide();
            }
        }
        self.shown = shown;
    }

    fn drop_page(&mut self, key: &TabKey) {
        if let Some(state) = self.pages.remove(key)
            && let Some(page) = state.page
        {
            self.ids.remove(&page.id());
            page.hide();
        }
    }

    /// `closePreviewSession`: the tab goes, and the server forgets it.
    pub fn close_tab(&mut self, key: &TabKey, cx: &mut Context<Self>) {
        self.drop_page(key);
        if let Some(thread) = self.threads.get_mut(&key.0) {
            thread.sessions.remove(&key.1);
        }
        self.stores.client.call(
            "preview.close",
            json!({"threadId": key.0, "tabId": key.1}),
        );
        cx.notify();
    }

    /// `usePreviewBridge`'s `reportStatus`, sent when the page's status changes.
    fn report(&mut self, key: &TabKey, _cx: &mut Context<Self>) {
        let snapshot = self.snapshot(key).cloned();
        if snapshot.as_ref().is_some_and(Snapshot::server_runtime) {
            return;
        }
        let Some(state) = self.pages.get_mut(key) else {
            return;
        };
        let status = state.nav_status(snapshot.as_ref());
        let Some(input) = model::report_input(&key.0, &key.1, &status, state.back, state.forward)
        else {
            return;
        };
        let failed = matches!(status, NavStatus::LoadFailed { .. });
        if !failed && state.last_report.as_ref() == Some(&input) {
            return;
        }
        state.last_report = Some(input.clone());
        self.stores.client.call("preview.reportStatus", input);
    }

    fn page_event(&mut self, id: PageId, event: PageEvent, cx: &mut Context<Self>) {
        if event == PageEvent::Exposed {
            cx.emit(BrowserEvent::Exposed);
            return;
        }
        let Some(key) = self.ids.get(&id).cloned() else {
            return;
        };
        let project = self.project_of(&key.0, cx);
        let Some(state) = self.pages.get_mut(&key) else {
            return;
        };
        match event {
            PageEvent::Url(url) => {
                if url != state.url && !url.is_empty() {
                    if origin_of(&url) != origin_of(&state.url) {
                        state.favicon = None;
                    }
                    state.url = url;
                    state.failed = None;
                }
            }
            PageEvent::Title(title) => {
                state.title = title.clone();
                let url = state.url.clone();
                if let Some(project) = &project
                    && state.profile_id != "incognito"
                {
                    self.history.set_title(project, &url, &title);
                    self.save_history();
                }
            }
            PageEvent::Loading(loading) => {
                state.loading = loading;
                if loading {
                    state.failed = None;
                }
            }
            PageEvent::History { back, forward } => {
                state.back = back;
                state.forward = forward;
            }
            PageEvent::LoadFailed {
                url,
                code,
                description,
            } => {
                state.loading = false;
                state.failed = Some(NavStatus::LoadFailed {
                    url: if url.is_empty() { state.url.clone() } else { url },
                    title: state.title.clone(),
                    code: code.into(),
                    description,
                });
            }
            PageEvent::Favicon { page_url, png } => {
                if let Some(origin) = origin_of(&page_url) {
                    state.favicon = Some((origin, Arc::new(Image::from_bytes(ImageFormat::Png, png))));
                }
            }
            PageEvent::Find { active, matches } => state.find = Some((active, matches)),
            PageEvent::Shortcut(keystroke) => {
                cx.emit(BrowserEvent::Shortcut(key.clone(), keystroke));
                return;
            }
            PageEvent::OpenTab(url) => {
                self.open_tab(&key.0, Some(url), None, cx);
                return;
            }
            PageEvent::Focused => {
                if let Some(page) = &state.page {
                    page.note_focused();
                }
                cx.emit(BrowserEvent::PageFocused(key.clone()));
                return;
            }
            PageEvent::Exposed => {}
        }
        self.report(&key, cx);
        cx.notify();
    }

    fn project_of(&self, thread_id: &str, cx: &App) -> Option<String> {
        let shell = &self.stores.shell.read(cx).shell;
        shell.thread(thread_id).map(|t| t.project_id.clone())
    }

    /// `addBrowserSurface` / `onOpenLink`: a new server session, then its tab in the panel.
    pub fn open_tab(
        &mut self,
        thread_id: &str,
        url: Option<String>,
        profile: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let profile = profile.unwrap_or_else(|| self.profiles(cx).1);
        let viewport = self
            .stores
            .prefs
            .read(cx)
            .prefs
            .client
            .get("browserDefaultViewport")
            .cloned()
            .unwrap_or_else(|| json!({"_tag": "fill"}));
        let mut input = json!({"threadId": thread_id, "viewport": viewport, "profileId": profile});
        if let Some(url) = &url {
            input["url"] = json!(url);
        }
        let reply = self.stores.client.call_with_reply("preview.open", input);
        let thread_id = thread_id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(snapshot)) => {
                    let Ok(snapshot) = serde_json::from_value::<Snapshot>(snapshot) else {
                        return;
                    };
                    let tab_id = snapshot.tab_id.clone();
                    let key = (thread_id.clone(), tab_id.clone());
                    let page = this.pages.entry(key).or_insert_with(|| PageState {
                        zoom: 1.0,
                        color_scheme: "system",
                        profile_id: snapshot.profile_id.clone().unwrap_or_else(|| profile.clone()),
                        ..Default::default()
                    });
                    if let Some(url) = url {
                        page.pending_url = Some(url);
                    }
                    this.threads
                        .entry(thread_id.clone())
                        .or_default()
                        .sessions
                        .insert(tab_id.clone(), snapshot);
                    super::update(&this.stores, &thread_id, cx, |panel| {
                        panel.open_browser(&tab_id)
                    });
                    cx.notify();
                }
                Ok(Err(error)) => this.stores.notify_error(
                    format!("Unable to open browser: {error}"),
                    cx,
                ),
                Err(_) => {}
            });
        })
        .detach();
    }

    /// The open tabs no panel holds any more lose their pages.
    pub fn retain(&mut self, open: &HashSet<TabKey>) {
        let gone: Vec<TabKey> = self
            .pages
            .keys()
            .filter(|key| !open.contains(*key))
            .cloned()
            .collect();
        for key in gone {
            self.drop_page(&key);
        }
    }
}

fn origin_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    Some(url.origin().ascii_serialization())
}

/// The thread of the route, when it has one.
pub fn route_thread(stores: &Stores, cx: &App) -> Option<String> {
    match stores.nav.read(cx).view() {
        Route::Thread(id) => Some(id.clone()),
        _ => None,
    }
}

/// `onAddBrowser` and the profile submenu: a new browser tab on the route's thread.
pub fn add(stores: &Stores, profile: Option<String>, cx: &mut App) {
    let Some(thread_id) = route_thread(stores, cx) else {
        // A draft has no thread for a session yet; its tab waits for the first address.
        if let Some(key) = super::panel_key(stores, cx) {
            super::update(stores, &key, cx, |panel| panel.upsert(Surface::Browser { tab_id: None }));
        }
        return;
    };
    let store = store(cx);
    store.update(cx, |store, cx| store.open_tab(&thread_id, None, profile, cx));
}

/// Takes every page off screen, while no browser tab shows.
pub fn hide_all(cx: &mut App) {
    if cx.try_global::<Global_>().is_some() {
        let store = store(cx);
        store.update(cx, |store, _| store.show_only(None));
    }
}

/// While a menu over the panel shows, a page in a child window would cover it.
pub fn set_covered(source: &'static str, covered: bool, cx: &mut App) {
    if super::webview::DRAWS_OVER_PAGE || cx.try_global::<Global_>().is_none() {
        return;
    }
    let store = store(cx);
    store.update(cx, |store, cx| {
        let changed = if covered {
            store.covering.insert(source)
        } else {
            store.covering.remove(source)
        };
        if changed {
            store.covered = !store.covering.is_empty();
            store.show_only(None);
            cx.notify();
        }
    });
}

/// Closing browser tabs ends their sessions on the server.
pub fn close(thread_id: &str, tab_ids: &[String], cx: &mut App) {
    if tab_ids.is_empty() || cx.try_global::<Global_>().is_none() {
        return;
    }
    let store = store(cx);
    store.update(cx, |store, cx| {
        for tab_id in tab_ids {
            store.close_tab(&(thread_id.to_owned(), tab_id.clone()), cx);
        }
    });
}
