//! Find in thread: `chat/ThreadFindBar.tsx`, `chat/useThreadFind.ts` and `chat/threadFindStore.ts`.
//!
//! [`FindStore`] is the one find there is (open in at most the thread the chat view shows): the
//! query, the server's results from `orchestration.searchThread` (or `searchThreadStream`, which
//! answers with the first match before it has counted the rest) and the selection. [`FindBar`]
//! is the floating field over the timeline. The timeline reads [`FindStore::view`] to paint the
//! matches and scroll to the selected one.

use crate::i18n::t;
use crate::client::StreamItem;
use crate::model::thread_find::{
    self as model, FindMatch, LocalSelection, SearchResult, Start, Target,
};
use crate::state::{Route, Stores, Toast};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    px,
};
use std::rc::Rc;
use std::time::Duration;

/// `useDebouncedValue(normalizedQuery, 100)`.
const QUERY_DEBOUNCE: Duration = Duration::from_millis(100);
/// Streamed content refreshes open results at most this often.
const REFRESH_AFTER: Duration = Duration::from_millis(300);
/// `THREAD_FIND_BAR_RESERVED_HEIGHT`: the bar and the gap under it, which the inline details
/// card moves down by while find is open.
pub const RESERVED_HEIGHT: f32 = BAR_HEIGHT + INSET;
pub const INSET: f32 = 12.;
const BAR_HEIGHT: f32 = 36.;
/// `--thread-details-panel-width`.
const BAR_WIDTH: f32 = 280.;

/// The bar's width on a canvas `canvas` wide: `min(--thread-details-panel-width, 100% - 1.5rem)`.
pub fn bar_width(canvas: f32) -> f32 {
    BAR_WIDTH.min(canvas - INSET * 2.).max(0.)
}

fn config_flag(name: &str, cx: &App) -> bool {
    let stores = Stores::get(cx);
    stores.config.read(cx).config.raw.get(name).and_then(serde_json::Value::as_bool) == Some(true)
}

/// `serverConfig.threadFind`.
pub fn supported(cx: &App) -> bool {
    config_flag("threadFind", cx)
}

struct GlobalFind(Entity<FindStore>);

impl Global for GlobalFind {}

/// The app's find, created on first use.
pub fn store(cx: &mut App) -> Entity<FindStore> {
    if let Some(global) = cx.try_global::<GlobalFind>() {
        return global.0.clone();
    }
    let store = cx.new(FindStore::new);
    cx.set_global(GlobalFind(store.clone()));
    store
}

/// The strip the inline details card leaves the bar while find is open on the shown thread.
pub fn reserved_top(cx: &App) -> f32 {
    let open = cx.try_global::<GlobalFind>().is_some_and(|global| {
        shown_thread(cx).is_some_and(|id| global.0.read(cx).is_open_in(&id))
    });
    if open { RESERVED_HEIGHT } else { 0. }
}

/// The thread the window shows, when it is a server thread.
fn shown_thread(cx: &App) -> Option<String> {
    match Stores::get(cx).nav.read(cx).view() {
        Route::Thread(id) => Some(id.clone()),
        _ => None,
    }
}

/// `chat.find` and the palette's "Find in current thread": opens find on the shown thread, or
/// refocuses it and searches again from the viewport. `false` when no thread is shown.
pub fn open_shown(cx: &mut App) -> bool {
    let Some(thread_id) = shown_thread(cx) else {
        return false;
    };
    if !supported(cx) {
        return false;
    }
    store(cx).update(cx, |store, cx| store.open(&thread_id, cx));
    true
}

/// The palette's find shortcut: ChatView ignores shortcuts while the palette is open, so it
/// opens find itself, or says the server cannot.
pub fn open_from_palette(cx: &mut App) {
    if shown_thread(cx).is_none() {
        return;
    }
    if !open_shown(cx) {
        let stores = Stores::get(cx);
        stores.show_toast(
            Toast::new(None, t("Thread search is unavailable on this server."))
                .description(t("Update the server to enable it.")),
            cx,
        );
    }
}

/// `readPosition`: where a search for the query starts in what the viewport shows, for the
/// named thread.
pub type PositionReader = Rc<dyn Fn(&str, &str, &App) -> Option<Start>>;
/// The skills user messages draw as chips, by name and label, which the server searches.
pub type SkillLabels = Rc<dyn Fn(&App) -> Vec<(String, String)>>;

/// What find needs from the timeline showing a thread (`attachThreadFindTimeline`).
pub struct Timeline {
    pub read_position: PositionReader,
    pub skills: SkillLabels,
}

/// What the timeline paints: `useThreadFind`'s `timelineProps`.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub thread_id: String,
    /// The query, folded, once the server found a match; empty otherwise.
    pub query: SharedString,
    pub active: Option<FindMatch>,
    /// Bumped by each search and step, so stepping back to a match reveals it again.
    pub navigation_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Loading,
    Error,
}

#[derive(Default)]
struct Remote {
    /// The query and theme the data answers (`useServerResults`' `key`).
    key: Option<(String, bool)>,
    data: Option<Rc<SearchResult>>,
    /// The request the data answers.
    navigation_id: u64,
    /// The query the debounce has settled on.
    settled: String,
    target: Option<Target>,
    pending: bool,
    error: bool,
    generation: u64,
    request: Option<Task<()>>,
    debounce: Option<Task<()>>,
}

pub struct FindStore {
    stores: Stores,
    /// The thread find is open in (`threadKey`).
    thread_id: Option<String>,
    query: String,
    offset: i64,
    start: Option<Start>,
    /// Each find shortcut bumps it, so an open bar refocuses and reselects its query.
    focus_request: u64,
    navigation_id: u64,
    request_id: u64,
    local: Option<LocalSelection>,
    remote: Remote,
    timeline: Option<Timeline>,
    /// The shown thread's content as last seen, which a change of refreshes open results.
    content: Option<(Option<String>, u64)>,
    refresh: Option<Task<()>>,
    /// A live refresh waited for a progressive search to settle.
    refresh_after_search: bool,
    _subscriptions: Vec<Subscription>,
}

impl FindStore {
    fn new(cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![
            // `retainThreadFindForRoute`: a route showing another thread closes find; Settings
            // and Usage draw over the thread and keep it.
            cx.observe(&stores.nav, |this, nav, cx| {
                let Some(thread_id) = this.thread_id.as_deref() else {
                    return;
                };
                let shown = matches!(nav.read(cx).view(), Route::Thread(id) if id == thread_id);
                if !shown {
                    this.close(cx);
                }
            }),
            // Streamed content refreshes open results, at most every 300ms.
            cx.observe(&stores.thread, |this, thread, cx| {
                let thread = thread.read(cx);
                // Opening a fold changes the rows, not the content.
                let content = (thread.thread_id.clone(), thread.detail.revision);
                if this.content.as_ref() == Some(&content) {
                    return;
                }
                let shown = content.0.as_deref() == this.thread_id.as_deref();
                this.content = Some(content);
                if !shown || this.query.trim().is_empty() || this.refresh.is_some() {
                    return;
                }
                this.refresh = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(REFRESH_AFTER).await;
                    let _ = this.update(cx, |this, cx| {
                        this.refresh = None;
                        this.refresh_live(cx);
                    });
                }));
            }),
        ];
        Self {
            stores,
            thread_id: None,
            query: String::new(),
            offset: 0,
            start: None,
            focus_request: 0,
            navigation_id: 0,
            request_id: 0,
            local: None,
            remote: Remote::default(),
            timeline: None,
            content: None,
            refresh: None,
            refresh_after_search: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn attach(&mut self, timeline: Timeline) {
        self.timeline = Some(timeline);
    }

    pub fn is_open_in(&self, thread_id: &str) -> bool {
        self.thread_id.as_deref() == Some(thread_id)
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn focus_request(&self) -> u64 {
        self.focus_request
    }

    fn read_position(&self, query: &str, cx: &App) -> Option<Start> {
        let thread_id = self.thread_id.as_deref()?;
        let timeline = self.timeline.as_ref()?;
        (timeline.read_position)(thread_id, query, cx)
    }

    /// `openThreadFind`: opens find, or refocuses it and restarts its search from the viewport.
    pub fn open(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if !self.is_open_in(thread_id) {
            self.reset();
            self.thread_id = Some(thread_id.to_owned());
        }
        self.focus_request += 1;
        let query = self.query.trim().to_owned();
        if !query.is_empty() {
            self.start = self.read_position(&query, cx);
            self.offset = 0;
            self.local = None;
            self.navigate();
        }
        self.sync(cx);
    }

    /// `closeThreadFind`.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.thread_id.is_none() {
            return;
        }
        self.reset();
        cx.notify();
    }

    /// `CLOSED_THREAD_FIND`, keeping the counters so a reopened find never repeats an id.
    fn reset(&mut self) {
        self.thread_id = None;
        self.query.clear();
        self.offset = 0;
        self.start = None;
        self.local = None;
        self.remote = Remote::default();
        self.refresh = None;
        self.refresh_after_search = false;
    }

    fn navigate(&mut self) {
        self.navigation_id += 1;
        self.request_id = self.navigation_id;
    }

    /// `setThreadFindQuery`: a new search starts from the viewport.
    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        if self.thread_id.is_none() || query == self.query {
            return;
        }
        self.start = self.read_position(query.trim(), cx);
        self.query = query;
        self.offset = 0;
        self.local = None;
        self.navigate();
        self.sync(cx);
    }

    /// The local step the selection is on, rebased onto the current result.
    fn local(&self) -> Option<LocalSelection> {
        model::rebase(
            self.local.as_ref(),
            self.remote.data.as_ref(),
            self.remote.navigation_id,
        )
    }

    fn count(&self) -> usize {
        self.remote.data.as_ref().map_or(0, |data| data.total)
    }

    fn counting(&self) -> bool {
        self.remote.data.as_ref().is_some_and(|data| !data.complete)
    }

    /// `step`: within the result's navigation the selection moves at once; past it, the
    /// server picks the match `delta` away from the selected one.
    pub fn step(&mut self, delta: i64, cx: &mut Context<Self>) {
        if self.count() == 0 || self.counting() {
            return;
        }
        let local = self.local();
        let answered = local
            .as_ref()
            .map_or(self.remote.navigation_id, |l| l.navigation_id);
        let pending = self.navigation_id != answered;
        let selected = local
            .as_ref()
            .map(|l| l.matched.clone())
            .or_else(|| self.remote.data.as_ref().and_then(|d| d.matched.clone()));
        let next_id = self.navigation_id + 1;
        let stepped = (!pending && !self.remote.pending && self.refresh.is_none())
            .then(|| self.remote.data.clone())
            .flatten()
            .and_then(|data| {
                model::local_step(
                    local.as_ref(),
                    &data,
                    self.remote.navigation_id,
                    delta,
                    next_id,
                )
            });
        self.navigation_id = next_id;
        match stepped {
            Some(selection) => {
                self.local = Some(selection);
                cx.notify();
            }
            None => {
                if !pending && let Some(selected) = selected {
                    self.start = Some(Start {
                        entry_id: selected.entry_id,
                        occurrence: selected.occurrence,
                    });
                }
                self.offset = if pending { self.offset + delta } else { delta };
                self.request_id = next_id;
                self.sync(cx);
            }
        }
    }

    /// `remote.refresh`: runs the current search again.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        match self.remote.target.clone() {
            Some(target) => self.send(target, cx),
            None => self.sync(cx),
        }
    }

    /// `refreshLiveResults`: recounts from the selected match, so streaming keeps it selected.
    fn refresh_live(&mut self, cx: &mut Context<Self>) {
        if self.thread_id.is_none() || self.query.trim().is_empty() {
            return;
        }
        // Paging updates coalesce while the server counts, so scans do not restart.
        if progressive(cx) && self.remote.pending {
            self.refresh_after_search = true;
            return;
        }
        let local = self.local();
        let answered = local
            .as_ref()
            .map_or(self.remote.navigation_id, |l| l.navigation_id);
        let selected = local
            .map(|l| l.matched)
            .or_else(|| self.remote.data.as_ref().and_then(|d| d.matched.clone()));
        let Some(selected) = selected.filter(|_| self.navigation_id == answered) else {
            self.retry(cx);
            return;
        };
        let start = Start {
            entry_id: selected.entry_id,
            occurrence: selected.occurrence,
        };
        if self.offset == 0
            && self.start.as_ref() == Some(&start)
            && self.request_id == self.navigation_id
        {
            self.retry(cx);
        } else {
            self.start = Some(start);
            self.offset = 0;
            self.request_id = self.navigation_id;
            self.sync(cx);
        }
    }

    /// Brings the request in line with the state: debounces a new query, then asks the server
    /// whenever what it should answer changed.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let query = self.query.trim().to_owned();
        if self.thread_id.is_none() || query.is_empty() {
            self.remote = Remote::default();
            cx.notify();
            return;
        }
        let key = (query.clone(), cx.theme().is_dark());
        if self.remote.key.as_ref() != Some(&key) {
            self.remote.key = Some(key);
            self.remote.data = None;
            self.remote.error = false;
            self.remote.target = None;
            self.remote.request = None;
        }
        if self.remote.settled != query {
            self.remote.pending = true;
            self.remote.debounce = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(QUERY_DEBOUNCE).await;
                let _ = this.update(cx, |this, cx| {
                    this.remote.debounce = None;
                    this.remote.settled = query;
                    this.sync(cx);
                });
            }));
            cx.notify();
            return;
        }
        self.remote.debounce = None;
        let target = Target {
            query,
            start: self.start.clone(),
            offset: self.offset,
        };
        if self.remote.target.as_ref() == Some(&target) && !self.remote.error {
            // The same search answers this navigation too.
            if !self.remote.pending {
                self.remote.navigation_id = self.request_id;
            }
            cx.notify();
            return;
        }
        self.send(target, cx);
    }

    fn send(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id.clone() else {
            return;
        };
        let skills = self
            .timeline
            .as_ref()
            .map(|timeline| (timeline.skills)(cx))
            .unwrap_or_default();
        let payload = target.payload(&thread_id, cx.theme().is_dark(), &skills);
        self.remote.generation += 1;
        let generation = self.remote.generation;
        self.remote.target = Some(target);
        self.remote.pending = true;
        self.remote.error = false;
        let client = self.stores.client.clone();
        let progressive = progressive(cx);
        self.remote.request = Some(cx.spawn(async move |this, cx| {
            if progressive {
                let items = client.stream("orchestration.searchThreadStream", payload);
                while let Ok(item) = items.recv().await {
                    let (result, done) = match item {
                        StreamItem::Item(value) => (Ok(Some(value)), false),
                        StreamItem::End(Ok(())) => (Ok(None), true),
                        StreamItem::End(Err(error)) => (Err(error), true),
                    };
                    if this
                        .update(cx, |this, cx| this.receive(generation, result, done, cx))
                        .is_err()
                        || done
                    {
                        return;
                    }
                }
                let _ = this.update(cx, |this, cx| this.receive(generation, Ok(None), true, cx));
            } else {
                let result = match client
                    .call_with_reply("orchestration.searchThread", payload)
                    .recv()
                    .await
                {
                    Ok(Ok(value)) => Ok(Some(value)),
                    Ok(Err(error)) => Err(error),
                    Err(_) => Err(String::new()),
                };
                let _ = this.update(cx, |this, cx| this.receive(generation, result, true, cx));
            }
        }));
        cx.notify();
    }

    fn receive(
        &mut self,
        generation: u64,
        result: Result<Option<serde_json::Value>, String>,
        done: bool,
        cx: &mut Context<Self>,
    ) {
        if generation != self.remote.generation {
            return;
        }
        match result.map(|value| value.map(|value| SearchResult::parse(&value))) {
            Ok(Some(Some(data))) => {
                self.remote.data = Some(Rc::new(data));
                self.remote.navigation_id = self.request_id;
                self.remote.error = false;
            }
            Ok(None) => {}
            Ok(Some(None)) | Err(_) => {
                self.remote.data = None;
                self.remote.error = true;
            }
        }
        if done {
            self.remote.pending = false;
            self.remote.request = None;
            if std::mem::take(&mut self.refresh_after_search) && !self.remote.error {
                self.refresh_live(cx);
            }
        }
        cx.notify();
    }

    /// What the timeline paints for `thread_id`, while find is open there.
    pub fn view(&self, thread_id: &str) -> Option<View> {
        if !self.is_open_in(thread_id) {
            return None;
        }
        let local = self.local();
        let data = self.remote.data.as_ref();
        let active = local
            .as_ref()
            .map(|l| l.matched.clone())
            .or_else(|| data.and_then(|d| d.matched.clone()));
        let found = data.is_some_and(|d| d.matched.is_some());
        Some(View {
            thread_id: thread_id.to_owned(),
            query: if found {
                model::fold(self.query.trim()).into()
            } else {
                SharedString::default()
            },
            active,
            navigation_id: local.map_or(self.remote.navigation_id, |l| l.navigation_id),
        })
    }

    fn status(&self) -> Option<Status> {
        if self.remote.error {
            Some(Status::Error)
        } else if self.remote.pending && self.remote.data.is_none() {
            Some(Status::Loading)
        } else {
            None
        }
    }
}

/// `serverConfig.threadFindProgressive`.
fn progressive(cx: &App) -> bool {
    config_flag("threadFindProgressive", cx)
}

/// Closing from the bar hands the keyboard to the composer.
pub enum FindBarEvent {
    Closed,
}

/// `ThreadFindBar`: `InputGroup variant="popover" size="lg"` with the count, the steps and close.
pub struct FindBar {
    store: Entity<FindStore>,
    input: Entity<InputState>,
    focus_request: u64,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FindBarEvent> for FindBar {}

impl FindBar {
    pub fn new(store: Entity<FindStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("Find in thread"))
                .validate(|text, _| text.chars().count() <= model::MAX_QUERY)
        });
        let focus_request = store.read(cx).focus_request();
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
                match event {
                    InputEvent::Change => {
                        let query = input.read(cx).value().to_string();
                        this.store.update(cx, |store, cx| store.set_query(query, cx));
                    }
                    InputEvent::PressEnter { shift, .. } => {
                        let delta = if *shift { -1 } else { 1 };
                        this.store.update(cx, |store, cx| store.step(delta, cx));
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                }
            }),
            cx.observe_in(&store, window, |this, store, window, cx| {
                let (query, request) = {
                    let store = store.read(cx);
                    (store.query().to_owned(), store.focus_request())
                };
                if this.input.read(cx).value().as_ref() != query {
                    this.input
                        .update(cx, |input, cx| input.set_value(query, window, cx));
                }
                if request != this.focus_request {
                    this.focus_request = request;
                    this.input.update(cx, |input, cx| {
                        input.focus(window, cx);
                        input.select_all(window, cx);
                    });
                }
                cx.notify();
            }),
        ];
        Self {
            store,
            input,
            focus_request,
            _subscriptions: subscriptions,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.close(cx));
        cx.emit(FindBarEvent::Closed);
    }

    fn step(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.step(delta, cx));
    }
}

impl Focusable for FindBar {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

/// `Button size="icon-xs" variant="ghost"` in a pill addon: a 24px circle with a 16px icon.
fn step_button(
    id: &'static str,
    icon: Lucide,
    label: String,
    enabled: bool,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    div()
        .id(id)
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_color(theme.muted_foreground)
        .tooltip(tip(label))
        .child(lucide(icon).size(px(16.)))
        .when(enabled, |b| b.cursor_pointer().hover(move |b| b.bg(accent)))
        .when(!enabled, |b| b.opacity(0.64))
}

impl Render for FindBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let store = self.store.read(cx);
        let has_query = !store.query().trim().is_empty();
        let status = store.status();
        let count = store.count();
        let counting = store.counting();
        let active_index = store
            .local()
            .map(|l| l.active_index)
            .or_else(|| store.remote.data.as_ref().map(|d| d.active_index))
            .unwrap_or(0);
        let no_results = has_query && status.is_none() && count == 0;
        let label: SharedString = match status {
            Some(Status::Loading) => t("Searching…").into(),
            Some(Status::Error) => t("Search failed").into(),
            None if !has_query => SharedString::default(),
            None if counting => "1/…".into(),
            None => model::format_count(active_index, count).into(),
        };
        let navigable = count > 0 && status != Some(Status::Loading) && !counting;
        let accent = theme.accent;
        let focused_border = theme.foreground.opacity(0.18);
        div()
            .id("thread-find-bar")
            .size_full()
            .flex()
            .items_center()
            .map(|d| popup::glass_backdrop(d, cx))
            .rounded(px(16.))
            .border_1()
            .border_color(popup::glass_border(cx))
            // A press anywhere on the bar puts the keyboard in its field, which then borders the
            // bar at 18% (`has-[input:focus-visible]`).
            .track_focus(&self.input.focus_handle(cx))
            .focus(move |s| s.border_color(focused_border))
            .text_color(theme.foreground)
            .tw_sm()
            .occlude()
            .capture_action(cx.listener(|this, _: &Escape, _, cx| this.close(cx)))
            .child(
                Input::new(&self.input)
                    .appearance(false)
                    .h(px(26.))
                    .flex_1()
                    .min_w_0()
                    .pl(px(15.))
                    .pr(px(6.)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h_full()
                    .pr_1()
                    .gap(px(2.))
                    .child(
                        div()
                            .min_w(px(40.))
                            .text_center()
                            .tw_xs()
                            // `tabular-nums`, so the count holds still as it steps.
                            .font_features(gpui_kit::FontFeatures(std::sync::Arc::new(
                                vec![("tnum".into(), 1)],
                            )))
                            .text_color(if no_results {
                                theme.danger
                            } else {
                                theme.muted_foreground
                            })
                            .child(label),
                    )
                    .when(status == Some(Status::Error), |h| {
                        h.child(
                            div()
                                .id("thread-find-retry")
                                .h(px(24.))
                                .px_2()
                                .flex()
                                .items_center()
                                .rounded_full()
                                .cursor_pointer()
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .hover(move |b| b.bg(accent))
                                .child(crate::i18n::t_jsx("Retry"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.store.update(cx, |store, cx| store.retry(cx))
                                })),
                        )
                    })
                    .child(
                        step_button(
                            "thread-find-previous",
                            Lucide::ChevronUp,
                            t("Previous match"),
                            navigable,
                            cx,
                        )
                        .when(navigable, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.step(-1, cx)))
                        }),
                    )
                    .child(
                        step_button(
                            "thread-find-next",
                            Lucide::ChevronDown,
                            t("Next match"),
                            navigable,
                            cx,
                        )
                        .when(navigable, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.step(1, cx)))
                        }),
                    )
                    .child(
                        step_button("thread-find-close", Lucide::X, t("Close find"), true, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            )
    }
}
