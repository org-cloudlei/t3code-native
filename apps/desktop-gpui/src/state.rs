//! Shared app state as separate GPUI entities, so a keystroke in the composer re-renders only
//! the composer and a streaming token only the timeline.

use crate::client::{ClientHandle, Event};
use crate::commands;
use crate::i18n::{t, t_with};
use crate::environment::EnvId;
use crate::environment::store::EnvironmentsStore;
use crate::model::config::ServerConfig;
use crate::model::thread::ThreadDetail;
use crate::model::timeline::{Expansion, Row, build_rows};
use crate::model::{Shell, ThreadShell};
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Starting(String),
    Connected,
    Lost(String),
}

pub struct ShellStore {
    pub shell: Shell,
    pub connection: Connection,
}

pub struct ConfigStore {
    pub config: ServerConfig,
}

pub struct ThreadStore {
    pub thread_id: Option<String>,
    /// Shared with views so a render can hold it without borrowing the app.
    pub detail: std::rc::Rc<ThreadDetail>,
    pub rows: Vec<Row>,
    expansions: HashMap<String, Expansion>,
    last_visit: Option<(String, Instant)>,
}

impl ThreadStore {
    pub fn new(thread_id: Option<String>) -> Self {
        Self {
            thread_id,
            detail: Default::default(),
            rows: Vec::new(),
            expansions: HashMap::new(),
            last_visit: None,
        }
    }

    /// Applies one `orchestration.subscribeThread` item and rebuilds the rows.
    pub fn apply(&mut self, item: Value) {
        // The completion marker changes nothing a view shows.
        if item.get("kind").and_then(Value::as_str) == Some("synchronized") {
            return;
        }
        std::rc::Rc::make_mut(&mut self.detail).apply_owned(item);
        self.rebuild();
    }

    /// `EnvironmentThreadState.loadEarlier`: pages older history into the window. With
    /// `through`, pages until that message (find, citations); with `work`, loads the work a
    /// collapsed group's anchor stands for. The task resolves with how it went.
    pub fn load_earlier(
        &mut self,
        through: Option<String>,
        work: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<LoadEarlier> {
        use crate::model::history::{HISTORY_LOAD_ERROR, Page, PageQuery, WORK_HISTORY_CHANGED_ERROR};
        let Some(thread_id) = self.thread_id.clone() else {
            return Task::ready(LoadEarlier::Noop);
        };
        let work_cursor = |detail: &ThreadDetail, anchor: &str| {
            detail
                .items
                .iter()
                .find(|i| i.id == anchor)
                .and_then(|i| i.raw.pointer("/deferredWork/cursor"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let history = &self.detail.history;
        let cursor = match &work {
            Some(anchor) => work_cursor(&self.detail, anchor),
            None => history.cursor.clone().filter(|_| history.has_more),
        };
        let Some(mut cursor) = cursor.filter(|_| self.detail.loaded) else {
            return Task::ready(LoadEarlier::Noop);
        };
        if work.is_none() {
            if history.loading {
                return Task::ready(LoadEarlier::Busy);
            }
            let history = &mut std::rc::Rc::make_mut(&mut self.detail).history;
            history.loading = true;
            history.error = None;
            cx.notify();
        }
        let client = Stores::get(cx).client.clone();
        cx.spawn(async move |this, cx| {
            // Whether the request still answers what the store shows: the window's cursor, or
            // the anchor's.
            let current = move |store: &ThreadStore, cursor: &str, work: Option<&str>| {
                store.thread_id.as_deref() == Some(thread_id.as_str())
                    && match work {
                        Some(anchor) => work_cursor(&store.detail, anchor).as_deref() == Some(cursor),
                        None => store.detail.history.cursor.as_deref() == Some(cursor),
                    }
            };
            let fail = |this: &gpui_kit::WeakEntity<ThreadStore>,
                        cx: &mut gpui_kit::AsyncApp,
                        cursor: &str,
                        work: Option<&str>,
                        message: String| {
                this.update(cx, |store, cx| {
                    if !current(store, cursor, work) {
                        return if work.is_some_and(|a| work_cursor(&store.detail, a).is_some()) {
                            LoadEarlier::Error(WORK_HISTORY_CHANGED_ERROR.into())
                        } else {
                            LoadEarlier::Noop
                        };
                    }
                    if work.is_none() {
                        let history = &mut std::rc::Rc::make_mut(&mut store.detail).history;
                        history.loading = false;
                        history.error = Some(message.clone());
                        cx.notify();
                    }
                    LoadEarlier::Error(message)
                })
                .unwrap_or(LoadEarlier::Noop)
            };
            let thread_id = this
                .read_with(cx, |store, _| store.thread_id.clone())
                .ok()
                .flatten()
                .unwrap_or_default();
            let views: &[Option<&'static str>] = if work.is_some() {
                &[Some("work")]
            } else if through.is_some() {
                &[Some("conversation"), None]
            } else {
                &[None]
            };
            loop {
                let mut next = None;
                for view in views {
                    let query = PageQuery {
                        cursor: cursor.clone(),
                        through_entry_id: work.clone().or_else(|| through.clone()),
                        view: *view,
                    };
                    let reply = client.thread_history_page(&thread_id, &query).recv().await;
                    let page = match reply {
                        Ok(Ok(body)) => Page::decode(body),
                        Ok(Err(error)) if !error.starts_with("Request failed") && !error.is_empty() => {
                            return fail(&this, cx, &cursor, work.as_deref(), error);
                        }
                        _ => return fail(&this, cx, &cursor, work.as_deref(), HISTORY_LOAD_ERROR.into()),
                    };
                    let complete = *view != Some("conversation");
                    let keep_paging = complete
                        && match &work {
                            Some(_) => page.next_cursor.is_some(),
                            None => through.is_none() && page.has_more && !page.starts_turn(),
                        };
                    if keep_paging && page.next_cursor.as_deref().is_none_or(|c| c == cursor) {
                        let message = if work.is_none() {
                            "History did not advance."
                        } else {
                            "Work history did not advance."
                        };
                        return fail(&this, cx, &cursor, work.as_deref(), message.into());
                    }
                    let next_cursor = page.next_cursor.clone();
                    let has_more = page.has_more;
                    let merged = this.update(cx, |store, cx| {
                        if !current(store, &cursor, work.as_deref()) {
                            return Err(if work.as_deref().is_some_and(|a| work_cursor(&store.detail, a).is_some()) {
                                LoadEarlier::Error(WORK_HISTORY_CHANGED_ERROR.into())
                            } else {
                                LoadEarlier::Noop
                            });
                        }
                        let detail = std::rc::Rc::make_mut(&mut store.detail);
                        detail.merge_page(page, work.as_deref().map(|a| (a, next_cursor.clone())));
                        detail.history = if work.is_none() && complete {
                            crate::model::history::History {
                                loading: keep_paging,
                                ..detail.history.after_page(next_cursor.clone(), has_more)
                            }
                        } else {
                            crate::model::history::History {
                                expanded: true,
                                ..detail.history.clone()
                            }
                        };
                        detail.revision += 1;
                        store.rebuild();
                        cx.notify();
                        Ok(())
                    });
                    match merged {
                        Ok(Ok(())) => {}
                        Ok(Err(result)) => return result,
                        Err(_) => return LoadEarlier::Noop,
                    }
                    next = if keep_paging { next_cursor } else { None };
                }
                match next {
                    None => return LoadEarlier::Loaded,
                    Some(next) => cursor = next,
                }
            }
        })
    }

    pub fn expansion(&self) -> Expansion {
        self.thread_id
            .as_ref()
            .and_then(|id| self.expansions.get(id))
            .cloned()
            .unwrap_or_default()
    }

    fn rebuild(&mut self) {
        self.rows = build_rows(&self.detail, &self.expansion());
    }

    pub fn toggle_fold(&mut self, run_id: &str, cx: &mut Context<Self>) {
        if let Some(id) = &self.thread_id {
            let expansion = self.expansions.entry(id.clone()).or_default();
            if !expansion.folds.remove(run_id) {
                expansion.folds.insert(run_id.to_owned());
            }
            self.rebuild();
            cx.notify();
        }
    }

    pub fn toggle_group(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(id) = &self.thread_id {
            let expansion = self.expansions.entry(id.clone()).or_default();
            if !expansion.groups.remove(key) {
                expansion.groups.insert(key.to_owned());
            }
            self.rebuild();
            cx.notify();
        }
    }
}

/// `ThreadHistoryLoadEarlierResult`.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadEarlier {
    Loaded,
    /// Nothing older to load, or the window it asked about is gone.
    Noop,
    /// An older page is already on its way.
    Busy,
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    /// A new thread in a project, before its first message.
    Draft {
        project_id: Option<String>,
    },
    Thread(String),
    Settings,
    /// A workspace page (`/pull-requests`, `/issues`, `/welcome`) or the Usage modal (`/usage`).
    Page(Page),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    PullRequests,
    Issues,
    Usage,
    /// `/welcome`, the whole window without the sidebar. `review_projects` is the
    /// `#projects:<environment>` shortcut from Settings → Projects: it finds projects at once
    /// and opens their list.
    Welcome { review_projects: bool },
    /// `/workflows` and its search (`Search::intern` keeps the page `Copy`).
    Workflows(&'static crate::model::workflows::Search),
}

impl Route {
    /// The thread (or draft) whose panels this route shows, keying per-thread panel state.
    pub fn panel_key(&self) -> String {
        match self {
            Route::Thread(id) => id.clone(),
            Route::Draft { project_id } => format!("draft:{}", project_id.as_deref().unwrap_or("")),
            // `PULL_REQUESTS_PANEL_REF` / `ISSUES_PANEL_REF`: the list pages' shared panels.
            Route::Page(Page::PullRequests) => PULL_REQUESTS_PANEL.into(),
            Route::Page(Page::Issues) => ISSUES_PANEL.into(),
            Route::Settings | Route::Page(_) => String::new(),
        }
    }

    /// `isAppModalPage`: Settings and Usage open over the last view.
    pub fn is_modal(&self) -> bool {
        matches!(self, Route::Settings | Route::Page(Page::Usage))
    }

    /// `isSidebarUtilityPage`: the pages the sidebar footer leaves with Back.
    pub fn is_utility_page(&self) -> bool {
        matches!(self, Route::Page(Page::PullRequests | Page::Issues | Page::Workflows(_)))
    }
}

pub const PULL_REQUESTS_PANEL: &str = "pull-requests-panel";
pub const ISSUES_PANEL: &str = "issues-panel";

pub struct Nav {
    pub route: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
    /// The Welcome page's `useBlocker`: set from Start until it lands, so leaving waits.
    pub hold: bool,
    hold_toast: Option<ToastId>,
}

impl Nav {
    /// The route the app shows: Settings and Usage open over the previous one.
    pub fn view(&self) -> &Route {
        if !self.route.is_modal() {
            return &self.route;
        }
        self.back
            .iter()
            .rev()
            .find(|r| !r.is_modal())
            .unwrap_or(&Route::Draft { project_id: None })
    }

    /// `mainAppHref`: the last view that is neither a modal nor a utility page, which the
    /// sidebar's Back returns to.
    pub fn main_route(&self) -> Route {
        std::iter::once(&self.route)
            .chain(self.back.iter().rev())
            .find(|r| !r.is_modal() && !r.is_utility_page())
            .cloned()
            .unwrap_or(Route::Draft { project_id: None })
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

pub use crate::model::toast::{Toast, ToastId, ToastKind};

/// The open folder's branch changes (`review.getDiffPreview`, metadata only), for the details
/// card's totals. Refetched when the folder's VCS status changes. The Diff panel reads its own
/// selection and patches (`ui::diff`).
#[derive(Default)]
pub struct DiffStore {
    pub cwd: Option<String>,
    pub preview: Option<crate::model::diff::DiffPreview>,
    pub loading: bool,
    status: Option<Value>,
    request: u64,
}

impl DiffStore {
    /// Fetches again when the folder or its status changed.
    pub fn sync(
        &mut self,
        cwd: Option<String>,
        status: Option<Value>,
        _full: bool,
        cx: &mut Context<Self>,
    ) {
        if cwd == self.cwd && status == self.status {
            return;
        }
        if cwd != self.cwd {
            self.preview = None;
        }
        self.cwd = cwd;
        self.status = status;
        self.fetch(cx);
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let Some(cwd) = self.cwd.clone() else { return };
        self.loading = true;
        self.request += 1;
        let request = self.request;
        let input = serde_json::json!({
            "cwd": cwd,
            "ignoreWhitespace": true,
            "sourceKind": "branch-range",
            "metadataOnly": true,
        });
        let reply = Stores::get(cx)
            .client
            .call_with_reply("review.getDiffPreview", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |store, cx| {
                // Only the newest request lands.
                if store.request != request {
                    return;
                }
                store.loading = false;
                if let Ok(Ok(value)) = result {
                    store.preview = crate::model::diff::DiffPreview::parse(&value);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// The stream key of `subscribeTerminalMetadata`; session keys carry two colons.
pub const TERMINAL_METADATA_KEY: &str = "terminal:metadata";

#[derive(Default)]
pub struct TerminalStore {
    pub sessions: HashMap<String, crate::model::terminal::TerminalSession>,
    pub metadata: crate::model::terminal::TerminalMetadata,
    /// Session keys whose `terminal.close` is in flight; their ids are not reused meanwhile.
    pub closing: std::collections::HashSet<String>,
    /// Closed session keys the server may still list; reconcile does not bring them back.
    pub suppressed: std::collections::HashSet<String>,
    /// The server ids last reconciled per thread, with the snapshot they came from.
    pub observed: HashMap<String, (String, Vec<String>)>,
    /// The view (`"drawer"` or a panel tab's surface id) that focuses its active terminal on its
    /// next render.
    pub focus_requested: Option<String>,
}

impl TerminalStore {
    pub fn key(thread_id: &str, terminal_id: &str) -> String {
        format!("terminal:{thread_id}:{terminal_id}")
    }

    fn apply(&mut self, key: &str, item: &Value) {
        if key == TERMINAL_METADATA_KEY {
            self.metadata.apply(item);
            return;
        }
        if let Some(session) = self.sessions.get_mut(key) {
            session.apply(item);
        }
    }
}

/// Which side panels are open (`chat/PanelLayoutControls.tsx`).
pub struct LayoutStore {
    pub sidebar_open: bool,
    pub sidebar_width: Pixels,
    /// `ThreadPanelVisibility` by thread or draft: whether the details card is open inline and
    /// whether its popover is, for when the canvas is too narrow for the card.
    details: HashMap<String, (bool, bool)>,
    /// The terminal drawer by thread; saved in `Prefs::terminal_drawers`.
    pub terminals: std::collections::BTreeMap<String, crate::model::terminal::DrawerState>,
    /// The right panel's tabs by thread or draft; saved in `Prefs::right_panels`.
    pub panels: std::collections::BTreeMap<String, crate::model::right_panel::PanelState>,
}

impl LayoutStore {
    pub fn terminal_open(&self, thread_id: &str) -> bool {
        self.terminals.get(thread_id).is_some_and(|drawer| drawer.open)
    }

    pub fn panel(&self, key: &str) -> Option<&crate::model::right_panel::PanelState> {
        self.panels.get(key)
    }

    pub fn right_open(&self, key: &str) -> bool {
        self.panels.get(key).is_some_and(|panel| panel.is_open)
    }

    /// The panel shows the Diff tab, so the diff loads in full rather than as totals.
    pub fn diff_visible(&self, key: &str) -> bool {
        self.panels.get(key).is_some_and(|panel| {
            panel.is_open && panel.active() == Some(&crate::model::right_panel::Surface::Diff)
        })
    }

    pub fn details_open(&self, key: &str, inline: bool) -> bool {
        let (inline_open, popover_open) = self.details.get(key).copied().unwrap_or((true, false));
        if inline { inline_open } else { popover_open }
    }

    pub fn set_details_open(&mut self, key: &str, inline: bool, open: bool) {
        let entry = self.details.entry(key.to_owned()).or_insert((true, false));
        if inline {
            entry.0 = open;
        } else {
            entry.1 = open;
        }
    }
}

/// The latest state of each named stream (`Command::Subscribe`).
pub struct StreamStore {
    pub items: HashMap<String, Value>,
}

impl StreamStore {
    /// Snapshot streams (`VcsStatusStreamEvent`) send `localUpdated` / `remoteUpdated` deltas
    /// after a snapshot; those patch the snapshot. Anything else replaces it.
    pub fn apply(&mut self, key: String, item: Value) {
        let field = match item.get("_tag").and_then(Value::as_str) {
            Some("localUpdated") => Some("local"),
            Some("remoteUpdated") => Some("remote"),
            _ => None,
        };
        match (field, self.items.get_mut(&key)) {
            (Some(field), Some(Value::Object(existing))) => {
                if let Some(value) = item.get(field) {
                    existing.insert(field.into(), value.clone());
                }
            }
            _ => {
                self.items.insert(key, item);
            }
        }
    }
}

pub struct PrefsStore {
    pub prefs: crate::prefs::Prefs,
}

impl PrefsStore {
    pub fn update(&mut self, f: impl FnOnce(&mut crate::prefs::Prefs), cx: &mut Context<Self>) {
        f(&mut self.prefs);
        self.prefs.save();
        cx.notify();
    }
}

/// `showThreadUndoNotice`'s kinds, as the sidebar footer names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoAction {
    Settled,
    Snoozed,
    Unpinned,
    Archived,
}

impl UndoAction {
    /// `SHORT_SUMMARY` (`SidebarThreadUndoNotice.tsx`), short enough for the footer row.
    pub fn short_summary(self, count: usize) -> String {
        let count = &crate::i18n::number(count);
        match self {
            Self::Settled => t_with("{count, plural, =1 {Settled,} other {Settled {count},}}", &[("count", count)]),
            Self::Snoozed => t_with("{count, plural, =1 {Snoozed,} other {Snoozed {count},}}", &[("count", count)]),
            Self::Unpinned => t_with("{count, plural, =1 {Unpinned,} other {Unpinned {count},}}", &[("count", count)]),
            Self::Archived => t_with("{count, plural, =1 {Archived,} other {Archived {count},}}", &[("count", count)]),
        }
    }
}

struct UndoEntry {
    action: UndoAction,
    thread_id: String,
    steps: Vec<Value>,
}

/// The thread actions the sidebar footer can still undo: the newest run of one kind, for five
/// seconds after the last of them.
#[derive(Default)]
pub struct UndoStore {
    entries: Vec<UndoEntry>,
    /// A new notice owns mod+z even inside a text field until another key is pressed.
    pub claimed: bool,
    expiry: Option<Task<()>>,
}

impl UndoStore {
    /// The latest action and how many of the newest entries share it.
    pub fn notice(&self) -> Option<(UndoAction, usize)> {
        let latest = self.entries.last()?.action;
        let count = self.entries.iter().rev().take_while(|e| e.action == latest).count();
        Some((latest, count))
    }
}

/// The stream key prefix of a thread shown beside the routed one.
pub const SIDE_THREAD_KEY: &str = "side-thread:";

/// Threads shown beside the routed one (side chats in the right panel), each on its own
/// `orchestration.subscribeThread` stream that lives while its view does.
#[derive(Default)]
pub struct SideThreads {
    stores: HashMap<String, Entity<ThreadStore>>,
}

impl SideThreads {
    /// Whether a stream for `thread_id` is open beside the routed thread.
    pub fn holds(&self, thread_id: &str) -> bool {
        self.stores.contains_key(thread_id)
    }
}

/// `planThreadUndo`: what restores a thread after it was settled, snoozed or unpinned.
pub fn undo_plan(action: UndoAction, thread: Option<&crate::model::ThreadShell>) -> Vec<Value> {
    let Some(thread) = thread else {
        return Vec::new();
    };
    let id = thread.id.as_str();
    let pin = commands::pin_at(id, thread.pin_order_key.as_deref());
    // Pinning clears snooze on the server, so a snooze is restored after the pin.
    let snooze = thread
        .snoozed_until
        .as_deref()
        .map(|until| commands::snooze(id, until));
    match action {
        UndoAction::Snoozed => vec![commands::unsnooze(id)],
        UndoAction::Unpinned => std::iter::once(pin).chain(snooze).collect(),
        // Settling clears a manual Active place; a pinned thread is placed by its pin instead.
        UndoAction::Settled => {
            let placement = if thread.pinned_at.is_some() {
                Some(pin)
            } else {
                thread
                    .active_order_key
                    .as_deref()
                    .map(|key| commands::reorder_active(id, key))
            };
            std::iter::once(commands::unsettle_restoring(id, thread.unsettled_at.as_deref()))
                .chain(placement)
                .chain(snooze)
                .collect()
        }
        UndoAction::Archived => vec![commands::unarchive(id)],
    }
}

#[derive(Clone)]
pub struct Stores {
    pub client: ClientHandle,
    pub shell: Entity<ShellStore>,
    pub config: Entity<ConfigStore>,
    pub thread: Entity<ThreadStore>,
    pub nav: Entity<Nav>,
    pub toasts: Entity<crate::ui::toast::ToastStore>,
    pub prefs: Entity<PrefsStore>,
    pub streams: Entity<StreamStore>,
    pub layout: Entity<LayoutStore>,
    pub diff: Entity<DiffStore>,
    pub terminals: Entity<TerminalStore>,
    pub undo: Entity<UndoStore>,
    pub side_threads: Entity<SideThreads>,
    /// The saved environments, their connections and configs.
    pub environments: Entity<EnvironmentsStore>,
    /// The environment the routed thread's stream was opened on.
    pub(crate) opened_on: std::rc::Rc<std::cell::RefCell<Option<EnvId>>>,
}

impl Global for Stores {}

impl Stores {
    pub fn init(client: ClientHandle, cx: &mut App) -> Self {
        let prefs = crate::prefs::Prefs::load();
        let catalog = crate::environment::catalog::Catalog::load();
        let main = crate::environment::store::main_env(&catalog);
        let config = cx.new(|_| ConfigStore {
            config: ServerConfig::default(),
        });
        let saved: Vec<_> = catalog
            .environments
            .iter()
            .filter(|e| e.enabled)
            .cloned()
            .collect();
        let local = catalog.local_environment_enabled;
        let environments = cx.new(|_| EnvironmentsStore::new(catalog, config.clone()));
        let stores = Self {
            shell: cx.new(|_| ShellStore {
                shell: Shell {
                    main: main.clone(),
                    ..Default::default()
                },
                connection: Connection::Starting(if local {
                    "Starting server…".into()
                } else {
                    "Connecting…".into()
                }),
            }),
            config,
            environments,
            opened_on: Default::default(),
            thread: cx.new(|_| ThreadStore::new(None)),
            side_threads: cx.new(|_| SideThreads::default()),
            nav: cx.new(|_| Nav {
                route: Route::Draft { project_id: None },
                back: Vec::new(),
                forward: Vec::new(),
                hold: false,
                hold_toast: None,
            }),
            toasts: cx.new(|_| crate::ui::toast::ToastStore::new()),
            diff: cx.new(|_| DiffStore::default()),
            terminals: cx.new(|_| TerminalStore::default()),
            undo: cx.new(|_| UndoStore::default()),
            layout: cx.new(|_| LayoutStore {
                sidebar_open: true,
                sidebar_width: px(crate::ui::sidebar::SIDEBAR_WIDTH),
                details: HashMap::new(),
                terminals: prefs.terminal_drawers.clone(),
                panels: prefs.right_panels.clone(),
            }),
            streams: cx.new(|_| StreamStore {
                items: HashMap::new(),
            }),
            prefs: cx.new(|_| PrefsStore { prefs }),
            client,
        };
        cx.set_global(stores.clone());
        for environment in &saved {
            stores.client.connect(environment);
        }
        stores.watch_connect(cx);
        let pump = stores.clone();
        cx.spawn(async move |cx| {
            while let Ok((env, event)) = pump.client.events.recv().await {
                cx.update(|cx| pump.handle(env, event, cx));
            }
        })
        .detach();
        stores
    }

    pub fn get(cx: &App) -> Self {
        cx.global::<Stores>().clone()
    }

    fn handle(&self, env: EnvId, event: Event, cx: &mut App) {
        crate::stats::bump(&crate::stats::EVENTS);
        let Some((env, event)) = self.handle_environment(env, event, cx) else {
            return;
        };
        // Connection notices and the main config are the main environment's; the others land in
        // their own stores above.
        let main = env == self.environments.read(cx).main;
        match event {
            Event::Status(_) | Event::Connected | Event::Disconnected(_) | Event::Config(_)
                if !main => {}
            Event::Status(status) => self.shell.update(cx, |store, cx| {
                store.connection = Connection::Starting(status);
                cx.notify();
            }),
            Event::Connected => self.shell.update(cx, |store, cx| {
                store.connection = Connection::Connected;
                cx.notify();
            }),
            Event::Disconnected(reason) => self.shell.update(cx, |store, cx| {
                store.connection = Connection::Lost(reason);
                cx.notify();
            }),
            Event::Config(item) => self.config.update(cx, |store, cx| {
                if let Some(path) = std::env::var_os("T3_DEBUG_CONFIG_DUMP")
                    .filter(|_| item.get("type").and_then(Value::as_str) == Some("snapshot"))
                {
                    let _ =
                        std::fs::write(path, serde_json::to_vec_pretty(&item).unwrap_or_default());
                }
                store.config.apply(&item);
                cx.notify();
            }),
            Event::Shell(item) => {
                self.shell.update(cx, |store, cx| {
                    store.shell.apply_env(&env, &item);
                    cx.notify();
                });
                self.record_visit(false, cx);
            }
            Event::State(_)
            | Event::Descriptor(_)
            | Event::DirectEndpoints { .. }
            | Event::RouteCredential { .. }
            | Event::SshCredential { .. } => {}
            Event::Thread { thread_id, item } => self.thread.update(cx, |store, cx| {
                if store.thread_id.as_deref() == Some(thread_id.as_str()) {
                    store.apply(item);
                    cx.notify();
                }
            }),
            Event::Stream { key, item } if key.starts_with(SIDE_THREAD_KEY) => {
                let id = &key[SIDE_THREAD_KEY.len()..];
                if let Some(store) = self.side_threads.read(cx).stores.get(id).cloned() {
                    store.update(cx, |store, cx| {
                        store.apply(item);
                        cx.notify();
                    });
                }
            }
            Event::Stream { key, item } if key.starts_with("terminal:") => {
                self.terminals.update(cx, |store, cx| {
                    store.apply(&key, &item);
                    cx.notify();
                })
            }
            Event::Stream { key, item } => self.streams.update(cx, |store, cx| {
                if std::env::var_os("T3_DEBUG_STREAMS").is_some() {
                    eprintln!(
                        "stream {key}: {}",
                        item.to_string().chars().take(300).collect::<String>()
                    );
                }
                store.apply(key, item);
                cx.notify();
            }),
            Event::Error(error) => self.notify_error(error, cx),
        }
    }

    /// Subscribes to a thread shown beside the routed one; `release_side_thread` ends it.
    pub fn open_side_thread(&self, thread_id: &str, cx: &mut App) -> Entity<ThreadStore> {
        if let Some(store) = self.side_threads.read(cx).stores.get(thread_id) {
            return store.clone();
        }
        let store = cx.new(|_| ThreadStore::new(Some(thread_id.to_owned())));
        self.side_threads.update(cx, |threads, _| {
            threads.stores.insert(thread_id.to_owned(), store.clone());
        });
        self.client.subscribe(
            format!("{SIDE_THREAD_KEY}{thread_id}"),
            "orchestration.subscribeThread",
            crate::client::thread_subscription(thread_id, None),
        );
        store
    }

    pub fn release_side_thread(&self, thread_id: &str, cx: &mut App) {
        let removed = self
            .side_threads
            .update(cx, |threads, _| threads.stores.remove(thread_id));
        if removed.is_some() {
            self.client
                .unsubscribe(format!("{SIDE_THREAD_KEY}{thread_id}"));
        }
    }

    pub fn navigate(&self, route: Route, cx: &mut App) {
        let previous = self.nav.read(cx).route.clone();
        if previous == route || self.held(cx) {
            return;
        }
        self.nav.update(cx, |nav, cx| {
            nav.back.push(previous);
            nav.forward.clear();
            nav.route = route.clone();
            cx.notify();
        });
        self.enter(route, cx);
    }

    /// `navigate({ replace: true })`: shows `route` in place of the current one.
    pub fn replace(&self, route: Route, cx: &mut App) {
        if self.nav.read(cx).route == route || self.held(cx) {
            return;
        }
        self.nav.update(cx, |nav, cx| {
            nav.route = route.clone();
            cx.notify();
        });
        self.enter(route, cx);
    }

    /// While the Welcome page holds the window, a navigation says why it waits instead.
    fn held(&self, cx: &mut App) -> bool {
        let (hold, toast) = {
            let nav = self.nav.read(cx);
            (nav.hold, nav.hold_toast)
        };
        if !hold {
            return false;
        }
        // One toast (`id: "welcome-finishing"`), however often the user tries.
        if let Some(id) = toast {
            self.close_toast(id, cx);
        }
        let toast = Toast::info(t("Finishing setup")).description(t("One moment."));
        let id = self.show_toast(toast, cx);
        self.nav.update(cx, |nav, _| nav.hold_toast = Some(id));
        true
    }

    pub fn go_back(&self, cx: &mut App) {
        if self.held(cx) {
            return;
        }
        let route = self.nav.update(cx, |nav, cx| {
            let route = nav.back.pop()?;
            nav.forward
                .push(std::mem::replace(&mut nav.route, route.clone()));
            cx.notify();
            Some(route)
        });
        if let Some(route) = route {
            self.enter(route, cx);
        }
    }

    pub fn go_forward(&self, cx: &mut App) {
        if self.held(cx) {
            return;
        }
        let route = self.nav.update(cx, |nav, cx| {
            let route = nav.forward.pop()?;
            nav.back
                .push(std::mem::replace(&mut nav.route, route.clone()));
            cx.notify();
            Some(route)
        });
        if let Some(route) = route {
            self.enter(route, cx);
        }
    }

    fn enter(&self, _: Route, cx: &mut App) {
        self.sync_view_env(cx);
        let route = self.nav.read(cx).view().clone();
        let thread_id = match &route {
            Route::Thread(id) => Some(id.clone()),
            _ => None,
        };
        let changed = self.thread.update(cx, |store, cx| {
            if store.thread_id == thread_id {
                return false;
            }
            store.thread_id = thread_id.clone();
            store.detail = Default::default();
            store.rows.clear();
            store.last_visit = None;
            cx.notify();
            true
        });
        if changed {
            *self.opened_on.borrow_mut() = thread_id
                .as_ref()
                .map(|id| self.client.route(Some(&serde_json::json!({ "threadId": id }))));
            self.client.open_thread(thread_id.as_deref());
            self.record_visit(true, cx);
        }
    }

    /// `threadVisits.ts`: tell the server the open thread was seen, at most every 10s.
    fn record_visit(&self, opened: bool, cx: &mut App) {
        let Some(thread_id) = self.thread.read(cx).thread_id.clone() else {
            return;
        };
        let Some(shell) = self.shell.read(cx).shell.thread(&thread_id).cloned() else {
            return;
        };
        let watermark = visit_watermark(&shell);
        let live = shell.is_live();
        let due = self.thread.update(cx, |store, _| {
            // Throttled to 10s only while a run streams; a settled run is acknowledged at once.
            let due = match &store.last_visit {
                Some((last, at)) => {
                    *last != watermark && (!live || at.elapsed() > Duration::from_secs(10))
                }
                None => true,
            };
            if due {
                store.last_visit = Some((watermark.clone(), Instant::now()));
            }
            due
        });
        if due && (opened || shell.last_visited_at.as_deref() < Some(watermark.as_str())) {
            self.client
                .dispatch(crate::commands::visit(&thread_id, &watermark, opened));
        }
    }

    pub fn dispatch(&self, command: Value) {
        self.client.dispatch(command);
    }

    /// An error toast that says only `text`.
    pub fn notify_error(&self, text: impl Into<SharedString>, cx: &mut App) {
        self.show_toast(Toast::error(text), cx);
    }

    /// `showThreadUndoNotice`: offers the undo in the sidebar footer for five seconds. A newer
    /// action on the same thread replaces its older undo, which would now fight it.
    pub fn undoable(&self, action: UndoAction, thread_id: &str, steps: Vec<Value>, cx: &mut App) {
        let thread_id = thread_id.to_owned();
        self.undo.update(cx, |store, cx| {
            store.entries.retain(|e| e.thread_id != thread_id);
            store.entries.push(UndoEntry {
                action,
                thread_id,
                steps,
            });
            store.claimed = true;
            store.expiry = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let _ = this.update(cx, |store, cx| {
                    store.entries.clear();
                    store.claimed = false;
                    cx.notify();
                });
            }));
            cx.notify();
        });
    }

    /// `undoLatestThreadAction`: restores the newest run of one kind.
    pub fn undo_latest(&self, cx: &mut App) -> bool {
        let steps = self.undo.update(cx, |store, cx| {
            let (_, count) = store.notice()?;
            let start = store.entries.len() - count;
            let group: Vec<Value> = store.entries.drain(start..).flat_map(|e| e.steps).collect();
            if store.entries.is_empty() {
                store.expiry = None;
            }
            cx.notify();
            Some(group)
        });
        let Some(steps) = steps else { return false };
        for step in steps {
            self.dispatch(step);
        }
        true
    }

    /// A toast with no type; `undo` adds an Undo button that dispatches it.
    pub fn notify(&self, text: impl Into<SharedString>, undo: Option<Value>, cx: &mut App) {
        let toast = Toast::new(None, text);
        let toast = match undo {
            Some(undo) => {
                let stores = self.clone();
                toast.action(t("Undo"), move |id, _, cx| {

                    stores.dispatch(undo.clone());
                    stores.close_toast(id, cx);
                })
            }
            None => toast,
        };
        self.show_toast(toast, cx);
    }

    /// A typed toast; one with no `timeout_secs` stays until dismissed (`timeout: 0`).
    pub fn toast(
        &self,
        kind: ToastKind,
        title: impl Into<SharedString>,
        description: Option<SharedString>,
        timeout_secs: Option<u64>,
        cx: &mut App,
    ) {
        let mut toast = Toast::new(Some(kind), title)
            .timeout(Duration::from_secs(timeout_secs.unwrap_or(0)));
        toast.description = description;
        self.show_toast(toast, cx);
    }

    /// `toastManager.add`.
    pub fn show_toast(&self, toast: Toast, cx: &mut App) -> ToastId {
        self.toasts.update(cx, |store, cx| store.add(toast, cx))
    }

    /// `toastManager.close`.
    pub fn close_toast(&self, id: ToastId, cx: &mut App) {
        self.toasts.update(cx, |store, cx| store.close(id, cx));
    }
}

/// The time a visit acknowledges: the shell's last change.
fn visit_watermark(shell: &ThreadShell) -> String {
    shell
        .updated_at
        .clone()
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::{StreamStore, UndoAction, UndoEntry, UndoStore, undo_plan};
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn undo_notice_groups_the_newest_run() {
        let entry = |action, id: &str| UndoEntry {
            action,
            thread_id: id.into(),
            steps: Vec::new(),
        };
        let store = UndoStore {
            entries: vec![
                entry(UndoAction::Snoozed, "a"),
                entry(UndoAction::Settled, "b"),
                entry(UndoAction::Settled, "c"),
            ],
            ..Default::default()
        };
        assert_eq!(store.notice(), Some((UndoAction::Settled, 2)));
        assert_eq!(UndoStore::default().notice(), None);
    }

    #[test]
    fn settle_undo_restores_pin_and_snooze() {
        let thread: crate::model::ThreadShell = serde_json::from_value(json!({
            "id": "t", "projectId": "p", "title": "T", "status": "idle",
            "pinnedAt": "2026-01-01T00:00:00Z", "pinOrderKey": "a0",
            "snoozedUntil": "2026-01-02T00:00:00Z", "unsettledAt": "2026-01-01T01:00:00Z",
        }))
        .unwrap();
        let steps = undo_plan(UndoAction::Settled, Some(&thread));
        let kinds: Vec<&str> = steps.iter().filter_map(|s| s["type"].as_str()).collect();
        assert_eq!(kinds, ["thread.unsettle", "thread.pin", "thread.snooze"]);
        assert_eq!(steps[0]["restoreUnsettledAt"], "2026-01-01T01:00:00Z");
        assert_eq!(steps[1]["orderKey"], "a0");
    }

    #[test]
    fn usage_opens_over_a_page_and_back_returns_to_the_main_view() {
        use super::{Nav, Page, Route};
        let nav = Nav {
            route: Route::Page(Page::Usage),
            back: vec![Route::Thread("t".into()), Route::Page(Page::PullRequests)],
            forward: Vec::new(),
            hold: false,
            hold_toast: None,
        };
        assert_eq!(nav.view(), &Route::Page(Page::PullRequests));
        assert_eq!(nav.main_route(), Route::Thread("t".into()));
        let fresh = Nav {
            route: Route::Page(Page::Issues),
            back: Vec::new(),
            forward: Vec::new(),
            hold: false,
            hold_toast: None,
        };
        assert_eq!(fresh.main_route(), Route::Draft { project_id: None });
    }

    #[test]
    fn stream_deltas_patch_the_snapshot() {
        let mut store = StreamStore {
            items: HashMap::new(),
        };
        store.apply(
            "vcs".into(),
            json!({"_tag": "snapshot", "local": {"refName": "main"}, "remote": null}),
        );
        store.apply(
            "vcs".into(),
            json!({"_tag": "remoteUpdated", "remote": {"aheadCount": 1}}),
        );
        let state = &store.items["vcs"];
        assert_eq!(state["local"]["refName"], "main");
        assert_eq!(state["remote"]["aheadCount"], 1);
        store.apply(
            "vcs".into(),
            json!({"_tag": "localUpdated", "local": {"refName": "dev"}}),
        );
        assert_eq!(store.items["vcs"]["local"]["refName"], "dev");
    }
}
