//! The Pull requests page (`PullRequestsPage.tsx`, `PullRequestsColumn.tsx`,
//! `PullRequestListGroups.tsx`, `PullRequestRow.tsx`, `PullRequestListEmptyState.tsx`,
//! `PullRequestListFilters.tsx`, `PullRequestCompactFilterMenu.tsx`): every project's pull
//! requests from `pullRequests.list`, grouped by the viewer's part in them.

use super::views::{self, Kind, MenuActions, SavedViews};
use super::{
    Menus, PAGE_GUTTER, PAGE_MAX, Tone, check_slot, item, menu_layer, menu_panel, option_icon,
    sub_trigger, submenu_layer, tone,
};
use crate::model::page_prefs::{self, PULL_REQUEST_PREFERENCES, PULL_REQUEST_VIEWS};
use crate::model::pull_requests::{
    self as model, AuthorFacet, Entry, Filters, Group, LabelFacet, ListPrefs, ListResult,
};
use crate::i18n::t_jsx;
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::state::{Page, Route, Stores};
use crate::theme;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(250);
/// `useLiveRefresh`: a view shown again after 10s reads again, and every 5 minutes while open.
const LIVE_MIN: Duration = Duration::from_secs(10);
const LIVE_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// One row of the virtualized page: the toolbar, a warning, a group header, a pull request or
/// the "load more" footer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Toolbar,
    Warning,
    Header(usize),
    Row(usize, usize),
    More,
}

fn all_label() -> String {
    t_ctx("All", "pull request filter")
}

const STATE_OPTIONS: [super::StaticOption; 4] = [
    ("all", all_label, Lucide::Layers),
    ("open", || t_ctx("Open", "pull request state"), Lucide::GitPullRequestArrow),
    ("closed", || t_ctx("Closed", "pull request state"), Lucide::GitPullRequestClosed),
    ("merged", || t_ctx("Merged", "pull request state"), Lucide::GitMerge),
];
const INVOLVEMENT_OPTIONS: [super::StaticOption; 3] = [
    ("all", all_label, Lucide::Layers),
    ("reviewing", || t_ctx("Reviewing", "pull request filter"), Lucide::Eye),
    ("authored", || t_ctx("Authored", "pull request filter"), Lucide::PenLine),
];
const SORT_OPTIONS: [super::StaticOption; 7] = [
    ("ready", || t("Merge readiness"), Lucide::ListChecks),
    ("blocked", || t("Blocked on me"), Lucide::UserLock),
    ("updated", || t("Recently updated"), Lucide::Clock),
    ("newest", || t("Newest shown"), Lucide::CalendarArrowDown),
    ("oldest", || t("Oldest shown"), Lucide::CalendarArrowUp),
    ("largest", || t("Largest shown"), Lucide::Maximize2),
    ("smallest", || t("Smallest shown"), Lucide::Minimize2),
];
const DRAFT_OPTIONS: [super::StaticOption; 3] = [
    ("all", all_label, Lucide::Layers),
    ("only", || t("Drafts only"), Lucide::GitPullRequestDraft),
    ("hide", || t("Hide drafts"), Lucide::EyeOff),
];
const REVIEW_OPTIONS: [super::StaticOption; 5] = [
    ("all", all_label, Lucide::Layers),
    ("approved", || t_ctx("Approved", "review decision"), Lucide::CircleCheck),
    ("changes-requested", || t("Changes requested"), Lucide::CircleX),
    ("review-required", || t("Review required"), Lucide::CircleDashed),
    ("none", || t("No reviews"), Lucide::CircleSlash),
];
const CHECKS_OPTIONS: [super::StaticOption; 3] = [
    ("all", all_label, Lucide::Layers),
    ("passing", || t_ctx("Passing", "checks filter"), Lucide::CircleCheck),
    ("failing", || t_ctx("Failing", "checks filter"), Lucide::CircleX),
];

/// The submenus of the Filters menu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sub {
    State,
    Involvement,
    Author,
    Labels,
    Draft,
    Review,
    Checks,
    Host,
    Project,
}

impl Sub {
    fn id(self) -> &'static str {
        match self {
            Self::State => "state",
            Self::Involvement => "involvement",
            Self::Author => "author",
            Self::Labels => "labels",
            Self::Draft => "draft",
            Self::Review => "review",
            Self::Checks => "checks",
            Self::Host => "host",
            Self::Project => "project",
        }
    }
}

pub struct PullRequestsView {
    stores: Stores,
    pub focus: FocusHandle,
    search: Entity<InputState>,
    author_search: Entity<InputState>,
    label_search: Entity<InputState>,
    prefs: ListPrefs,
    /// The text the hosts were last asked to match (`sentQuery`), behind the typing.
    sent: String,
    debounce: Option<Task<()>>,
    /// The latest answer and the scope it answers.
    result: Option<ListResult>,
    result_key: String,
    pending: bool,
    request: u64,
    error: Option<String>,
    page_size: u64,
    continuing: bool,
    refreshing: bool,
    stats: HashMap<String, (u64, u64)>,
    hosted_authors: Vec<model::Actor>,
    hosted_labels: Vec<model::Label>,
    groups: Vec<Group>,
    lines: Vec<Line>,
    list: ListState,
    menus: Menus,
    /// The toolbar has scrolled away, so the header carries the compact filters
    /// (`PullRequestsColumn`'s `condensed`), and its search is open.
    condensed: bool,
    search_open: bool,
    views: SavedViews<ListPrefs>,
    loaded_at: Option<Instant>,
    shown: bool,
    /// Shift alone is held: the rows show their quick actions (`PullRequestSpeedModeProvider`).
    speed: bool,
    /// Rows a quick action runs for, and the closes a sweep collects (`closeSweepKeys`).
    acting: HashMap<String, String>,
    sweep: Option<Vec<String>>,
    /// The click that ends a sweep must not also close the row it started on.
    swept: bool,
    /// The stack a row's popover lists (`pullRequests.stack`), for the row it opened from.
    stack: Option<(Entry, Option<Value>, Option<String>)>,
    _live: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl PullRequestsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let prefs: ListPrefs = page_prefs::read::<ListPrefs>(PULL_REQUEST_PREFERENCES)
            .unwrap_or_default()
            .normalized();
        let query = prefs.q.clone().unwrap_or_default();
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("Search pull requests, or label:bug"))
                .default_value(query.clone())
        });
        let author_search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search authors")));
        let label_search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search labels")));
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, state, event: &InputEvent, _, cx| {
                match event {
                    InputEvent::Change => {
                        let text = state.read(cx).value().to_string();
                        this.set_query(text, cx);
                    }
                    InputEvent::PressEnter { .. } => {
                        let text = state.read(cx).value().trim().to_string();
                        this.send(text, cx);
                    }
                    InputEvent::Blur if this.search_open => {
                        this.search_open = false;
                        cx.notify();
                    }
                    _ => {}
                }
            }),
            cx.subscribe(&author_search, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.search_options("authors", cx);
                }
            }),
            cx.subscribe(&label_search, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.search_options("labels", cx);
                }
            }),
            cx.observe(&stores.config, |this, _, cx| {
                // The page opened before the server said what it supports.
                if this.shown && this.result.is_none() && !this.pending {
                    this.fetch(false, cx);
                }
                cx.notify()
            }),
            cx.observe(&stores.shell, |_, _, cx| cx.notify()),
            // The row the panel shows is highlighted.
            cx.observe(&stores.layout, |_, _, cx| cx.notify()),
            cx.observe(&stores.nav, |this, nav, cx| {
                let shown = *nav.read(cx).view() == Route::Page(Page::PullRequests);
                if shown && !this.shown {
                    this.arrive(cx);
                }
                if !shown {
                    this.menus.close();
                    this._live = None;
                }
                this.shown = shown;
            }),
        ];
        let views = SavedViews::load(PULL_REQUEST_VIEWS, Kind::PullRequest);
        let sent = model::parse_query(&query).0;
        let mut this = Self {
            stores,
            focus: cx.focus_handle(),
            search,
            author_search,
            label_search,
            prefs,
            sent: if query.trim().is_empty() { String::new() } else { query.trim().to_owned() },
            debounce: None,
            result: None,
            result_key: String::new(),
            pending: false,
            request: 0,
            error: None,
            page_size: model::PAGE_SIZE,
            continuing: false,
            refreshing: false,
            stats: HashMap::new(),
            hosted_authors: Vec::new(),
            hosted_labels: Vec::new(),
            groups: Vec::new(),
            lines: vec![Line::Toolbar],
            list: ListState::new(1, ListAlignment::Top, px(600.)),
            menus: Menus::default(),
            condensed: false,
            search_open: false,
            views,
            loaded_at: None,
            shown: false,
            speed: false,
            acting: HashMap::new(),
            sweep: None,
            swept: false,
            stack: None,
            _live: None,
            _subscriptions: subscriptions,
        };
        let _ = sent;
        this.rebuild(cx);
        this
    }

    /// `PullRequestCompactFilterMenu` in the condensed header: a muted ghost trigger naming the
    /// current value.
    fn compact_trigger(&self, id: &'static str, label: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let (accent, foreground) = (theme.accent, theme.foreground);
        let trigger = h_flex()
            .id(id)
            .h(px(28.))
            .min_w_0()
            .px(px(9.))
            .gap(px(6.))
            .rounded(px(8.))
            .tw_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(move |s| s.bg(accent).text_color(foreground))
            .child(div().min_w_0().truncate().child(label))
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(12.))
                    .flex_none()
                    .text_color(theme.muted_foreground.opacity(0.7)),
            );
        self.menu_trigger(id, trigger, cx)
    }

    /// The header once the toolbar has scrolled away: the title and compact state, involvement
    /// and host menus, then an expandable search and a compact refresh.
    fn render_condensed_header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let expanded = self.search_open || !self.prefs.query().is_empty();
        let find = |options: &[super::StaticOption], value: &str| {
            options.iter().find(|o| o.0 == value).map_or_else(all_label, |o| (o.1)())
        };
        let state = self.compact_trigger("c-state", find(&STATE_OPTIONS, &self.prefs.state), cx).flex_none();
        let involvement =
            self.compact_trigger("c-involvement", find(&INVOLVEMENT_OPTIONS, &self.prefs.involvement), cx);
        let hosts = self.host_options();
        let host = (hosts.len() > 2).then(|| {
            let label = hosts
                .iter()
                .find(|o| Some(&o.0) == self.prefs.host.as_ref())
                .map_or_else(|| t_ctx("All", "all hosts"), |o| o.1.clone());
            self.compact_trigger("c-host", label, cx)
        });
        let accent = theme.accent;
        let ghost = |id: &'static str, icon: Lucide| {
            div()
                .id(id)
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(accent))
                .child(lucide(icon).size(px(16.)).text_color(theme.muted_foreground))
        };
        let search: AnyElement = if expanded {
            div()
                .w(px(224.))
                .min_w(px(96.))
                .flex_shrink(1.)
                .child(super::search_field(&self.search, false, cx))
                .into_any_element()
        } else {
            ghost("c-search", Lucide::Search)
                .tooltip(tip(t("Search pull requests")))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.search_open = true;
                    this.focus_search(window, cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let refresh = ghost("c-refresh", Lucide::RefreshCw)
            .tooltip(tip(t("Refresh pull requests")))
            .when(self.refreshing || self.pending, |d| d.opacity(0.64))
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        let toggle = div()
            .id("pull-requests-header-right-panel")
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .tooltip(tip(t("Select a pull request first")))
            .child(lucide(Lucide::PanelRight).size(px(16.)).text_color(theme.muted_foreground));
        crate::ui::chrome::drag_area(h_flex().id("pull-requests-header"))
            .h(px(crate::ui::chrome::top_bar()))
            .flex_none()
            .pl_5()
            .pr(px(crate::ui::chrome::CONTROLS_RIGHT + 1.))
            .gap_3()
            .bg(theme.background)
            .child(
                h_flex()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_3()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .when(!expanded, |d| {
                        d.child(div().flex_none().text_color(theme.foreground).child(t("Pull requests")))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(crate::theme::extra(cx).icon_muted)
                                    .child("/"),
                            )
                    })
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .block_mouse_except_scroll()
                            .child(state)
                            .child(involvement)
                            .children(host),
                    ),
            )
            .child(div().flex_1().min_w_0())
            .child(
                h_flex()
                    .flex_shrink(1.)
                    .gap(px(6.))
                    .block_mouse_except_scroll()
                    .child(search)
                    .child(refresh.block_mouse_except_scroll()),
            )
            .child(toggle.block_mouse_except_scroll())
            .into_any_element()
    }

    /// The page was navigated to: focus the search, read the list (again after 10s away), and
    /// keep it fresh every five minutes while it stays open.
    fn arrive(&mut self, cx: &mut Context<Self>) {
        let stale = self
            .loaded_at
            .is_none_or(|at| at.elapsed() >= LIVE_MIN);
        if self.result.is_none() || stale {
            self.fetch(false, cx);
        }
        self._live = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIVE_INTERVAL).await;
                let alive = this.update(cx, |this, cx| {
                    if this.shown && !this.pending {
                        this.fetch(false, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Escape closes the name dialog, then an open menu, then clears a typed query
    /// (`PullRequestSearchInput`), and otherwise leaves the page for the one before it.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.views.editor.take().is_some() {
            cx.notify();
            return;
        }
        if self.menus.open.is_some() {
            self.close_menus(cx);
            return;
        }
        if self.search.read(cx).focus_handle(cx).is_focused(window) && !self.prefs.query().is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            self.set_query(String::new(), cx);
            return;
        }
        let stores = self.stores.clone();
        if stores.nav.read(cx).can_go_back() {
            stores.go_back(cx);
        } else {
            stores.navigate(Route::Draft { project_id: None }, cx);
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |state, cx| state.focus(window, cx));
    }

    fn supported(&self, cx: &App) -> (bool, bool) {
        let config = &self.stores.config.read(cx).config;
        let known = !config.raw.is_null();
        (known, known)
    }

    fn typed(&self) -> (String, Filters) {
        model::parse_query(self.prefs.query())
    }

    /// The filters the hosts are asked with: the menu's, overridden by the sent qualifiers.
    fn sent_filters(&self) -> (String, Filters) {
        let (text, typed) = model::parse_query(&self.sent);
        (text, self.prefs.menu_filters().overlaid(&typed))
    }

    fn scope_key(&self) -> String {
        let (text, filters) = self.sent_filters();
        model::list_input(&self.prefs, &text, &filters, 0).to_string()
    }

    fn set_query(&mut self, text: String, cx: &mut Context<Self>) {
        self.update_prefs(|prefs| prefs.q = Some(text.clone()), cx);
        let sent = text.trim().to_owned();
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.send(sent, cx));
        }));
    }

    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        self.debounce = None;
        if text != self.sent {
            self.sent = text;
            self.fetch(false, cx);
        }
        self.rebuild(cx);
    }

    /// `updateListScope`: writes the remembered scope and reads the list it names.
    fn update_prefs(&mut self, change: impl FnOnce(&mut ListPrefs), cx: &mut Context<Self>) {
        let before = self.scope_key();
        change(&mut self.prefs);
        self.prefs = self.prefs.normalized();
        page_prefs::write(PULL_REQUEST_PREFERENCES, &self.prefs);
        if self.scope_key() != before {
            self.page_size = model::PAGE_SIZE;
            self.fetch(false, cx);
        }
        self.rebuild(cx);
    }

    /// `pullRequests.list` for the page's scope; `more` carries on from the last answer.
    fn fetch(&mut self, more: bool, cx: &mut Context<Self>) {
        let (text, filters) = self.sent_filters();
        let mut input = model::list_input(&self.prefs, &text, &filters, self.page_size);
        let next = self
            .result
            .as_ref()
            .filter(|_| more && self.result_key == self.scope_key())
            .map(|r| r.next_cursors.clone())
            .filter(|c| !c.is_empty());
        if let Some(cursors) = &next {
            input["cursors"] = Value::Object(cursors.clone());
        } else if more {
            self.page_size = (self.page_size + model::PAGE_SIZE).min(model::MAX_PAGE_SIZE);
            input["limit"] = json!(self.page_size);
        }
        self.continuing = next.is_some();
        self.request += 1;
        let request = self.request;
        let key = self.scope_key();
        self.pending = true;
        let reply = self.stores.client.call_with_reply("pullRequests.list", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.request != request {
                    return;
                }
                this.pending = false;
                this.loaded_at = Some(Instant::now());
                match result {
                    Ok(Ok(value)) => {
                        let mut answer = ListResult::parse(&value);
                        if this.continuing
                            && let Some(held) = this.result.as_ref().filter(|_| this.result_key == key)
                        {
                            let known: std::collections::HashSet<String> =
                                held.entries.iter().map(Entry::key).collect();
                            let mut entries = held.entries.clone();
                            entries.extend(answer.entries.into_iter().filter(|e| !known.contains(&e.key())));
                            answer.entries = entries;
                        }
                        this.error = None;
                        this.result = Some(answer);
                        this.result_key = key;
                        this.fetch_stats(cx);
                    }
                    // `${environmentLabel}: ${message}`.
                    Ok(Err(error)) => {
                        let label = this.stores.config.read(cx).config.environment_label();
                        this.error = Some(format!("{label}: {error}"))
                    }
                    Err(_) => {
                        let label = this.stores.config.read(cx).config.environment_label();
                        this.error = Some(format!("{label}: The server did not answer."))
                    }
                }
                this.continuing = false;
                this.rebuild(cx);
            });
        })
        .detach();
        self.rebuild(cx);
    }

    /// `pullRequests.listStats` for the rows the listing sent without counts.
    fn fetch_stats(&mut self, cx: &mut Context<Self>) {
        let Some(result) = &self.result else { return };
        let refs = model::stats_refs(&result.entries, &self.stats);
        if refs.is_empty() {
            return;
        }
        let reply = self
            .stores
            .client
            .call_with_reply("pullRequests.listStats", json!({ "refs": refs }));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(value)) = reply.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for (host, repository, number, additions, deletions) in model::parse_stats(&value) {
                    let key = match host {
                        Some(host) => format!("{host}:{repository}#{number}"),
                        None => format!("*:{repository}#{number}"),
                    };
                    this.stats.insert(key, (additions, deletions));
                }
                this.rebuild(cx);
            });
        })
        .detach();
    }

    /// `refreshFromHost`: forget what the server cached, then read the list again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        self.stats.clear();
        let reply = self
            .stores
            .client
            .call_with_reply("pullRequests.invalidate", json!({}));
        cx.spawn(async move |this, cx| {
            let _ = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                this.page_size = model::PAGE_SIZE;
                this.fetch(false, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// `pullRequests.filterOptions`: the host's authors or labels matching the picker's search.
    fn search_options(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        let state = if kind == "authors" {
            &self.author_search
        } else {
            &self.label_search
        };
        let query: String = state.read(cx).value().trim().chars().take(100).collect();
        let mut input = json!({ "kind": kind });
        if let Some(project) = &self.prefs.project_id {
            input["projectId"] = json!(project);
        }
        if let Some(host) = &self.prefs.host {
            input["host"] = json!(host);
        }
        if !query.is_empty() {
            input["query"] = json!(query);
        }
        let reply = self
            .stores
            .client
            .call_with_reply("pullRequests.filterOptions", input);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let Ok(Ok(value)) = reply.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if kind == "authors" {
                    this.hosted_authors = crate::model::decode_list(value.get("authors"));
                } else {
                    this.hosted_labels = crate::model::decode_list(value.get("labels"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Regroups the held rows under the current scope, sort, typed text and stats, and lays the
    /// virtualized lines out again.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let (text, typed) = self.typed();
        let local = self.prefs.menu_filters().overlaid(&typed);
        let mut groups = match &self.result {
            Some(result) => {
                let mut result = result.clone();
                if self.result_key != self.scope_key() {
                    // `narrowPullRequestsToFilters`: rows held from another scope, while it loads.
                    result.entries.retain(|e| {
                        (self.prefs.state == "all" || e.state == self.prefs.state)
                            && self.prefs.project_id.as_ref().is_none_or(|p| *p == e.project_id)
                            && self.prefs.host.as_ref().is_none_or(|h| *h == e.host)
                    });
                }
                for entry in &mut result.entries {
                    model::with_stats(entry, &self.stats);
                }
                let settled = self.sent == self.prefs.query();
                let groups = model::groups(&result, &self.prefs.involvement, &local, &text, settled);
                let groups = if text.is_empty() {
                    groups
                } else {
                    groups
                        .into_iter()
                        .map(|mut g| {
                            g.entries = model::rank_matches(g.entries, &text);
                            g
                        })
                        .collect()
                };
                model::sort_groups(groups, self.prefs.sort(), &text, &self.prefs.involvement)
            }
            None => Vec::new(),
        };
        groups.retain(|g| !g.entries.is_empty());
        let mut lines = vec![Line::Toolbar];
        let shown: usize = groups.iter().map(|g| g.entries.len()).sum();
        if shown > 0 {
            if self.error.is_some() {
                lines.push(Line::Warning);
            }
            for (index, group) in groups.iter().enumerate() {
                if !group.label.is_empty() {
                    lines.push(Line::Header(index));
                }
                lines.extend((0..group.entries.len()).map(|row| Line::Row(index, row)));
            }
            if self.result.as_ref().is_some_and(|r| r.truncated) {
                lines.push(Line::More);
            }
        }
        if lines != self.lines {
            self.list.splice(0..self.lines.len(), lines.len());
        }
        self.lines = lines;
        self.groups = groups;
        cx.notify();
    }

    fn shown_count(&self) -> usize {
        self.groups.iter().map(|g| g.entries.len()).sum()
    }

    fn render_line(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(index).copied() else {
            return div().into_any_element();
        };
        let inner = match line {
            Line::Toolbar => self.render_toolbar(window, cx).into_any_element(),
            Line::Warning => {
                let error = self.error.clone().unwrap_or_default();
                let view = cx.entity().downgrade();
                div()
                    .pb_3()
                    .child(super::kept_rows_warning(
                        t_with("{error} Showing the last pull requests loaded.", &[("error", &error)]),
                        Rc::new(move |_, cx| {
                            let _ = view.update(cx, |this, cx| this.fetch(false, cx));
                        }),
                        cx,
                    ))
                    .into_any_element()
            }
            Line::Header(group) => self.render_group_header(group, cx),
            Line::Row(group, row) => self.render_row(group, row, window, cx),
            Line::More => self.render_more(cx),
        };
        let top = if line == Line::Toolbar { 24. } else { 0. };
        let bottom = if index + 1 == self.lines.len() { 48. } else { 0. };
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(PAGE_GUTTER))
            .child(div().w_full().max_w(px(PAGE_MAX - 48.)).pt(px(top)).pb(px(bottom)).child(inner))
            .into_any_element()
    }

    fn menu_trigger(
        &self,
        id: &'static str,
        element: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = self.menus.is_open(id);
        let accent = cx.theme().accent;
        element
            .relative()
            .when(open, |d| d.bg(accent.opacity(0.5)))
            .child(self.menus.anchors.recorder(id))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.menus.toggle(id);
                if this.menus.is_open("filters") {
                    this.author_search
                        .update(cx, |s, cx| s.set_value("", window, cx));
                    this.label_search
                        .update(cx, |s, cx| s.set_value("", window, cx));
                }
                cx.notify();
            }))
    }

    /// The in-flow toolbar: search, Sort, Filters, Views, the provider filter and refresh.
    fn render_toolbar(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = !self.prefs.query().is_empty();
        let busy = typed && (self.sent != self.prefs.query() || self.pending);
        let filters = self.filter_count();
        let theme = cx.theme().clone();
        let (view, modified) = match self.views.current(&self.prefs, |a, b| a.same_view(b)) {
            Some((view, modified)) => (Some(view.name), modified),
            None => (None, false),
        };
        let provider_label = match &self.prefs.host {
            None => t_ctx("All", "all hosts"),
            Some(_) => String::new(),
        };
        let host_icon = self
            .prefs
            .host
            .as_ref()
            .map(|host| self.host_icon(host));
        let sort = self.menu_trigger(
            "sort",
            super::toolbar_button("pr-sort", Lucide::ArrowDownUp, t_ctx("Sort", "verb, sort a list"), cx)
                .tooltip(tip(t("Sort pull requests"))),
            cx,
        );
        let filters_button = self.menu_trigger(
            "filters",
            super::toolbar_button("pr-filters", Lucide::ListFilter, t_jsx("Filters"), cx)
                .when(filters > 0, |d| d.child(super::count_pill(filters, cx))),
            cx,
        );
        let views_button = self.menu_trigger(
            "views",
            views::trigger("pr-views", view.as_deref(), modified, cx)
                .tooltip(tip(view.clone().unwrap_or_else(|| Kind::PullRequest.label()))),
            cx,
        );
        let provider = self.menu_trigger(
            "provider",
            match host_icon {
                Some(icon) => crate::ui::dialog::button("pr-provider", None, "", crate::ui::dialog::Variant::Outline, cx)
                    .w(px(32.))
                    .px_0()
                    .child(icon),
                None => super::toolbar_button("pr-provider", Lucide::Plug2, provider_label, cx),
            }
            .tooltip(tip(t("Filter by provider"))),
            cx,
        );
        let refresh = super::refresh_button("pr-refresh", self.refreshing || self.pending, t("Refresh pull requests"), cx)
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        let _ = theme;
        // `@lg/pr-list`: below it the search takes its own row and the buttons wrap under it.
        let narrow = self.menus.anchors.narrower("pr-toolbar", super::LIST_LG);
        h_flex()
            .relative()
            .w_full()
            .flex_wrap()
            .gap_2()
            .pb(px(17.))
            .child(self.menus.anchors.width_recorder("pr-toolbar", super::LIST_LG))
            .child(
                div()
                    .min_w_0()
                    .map(|d| if narrow { d.w_full() } else { d.flex_1() })
                    .child(super::search_field(&self.search, busy, cx)),
            )
            .child(sort)
            .child(filters_button)
            .child(views_button)
            .child(provider)
            .child(refresh)
    }

    fn host_icon(&self, host: &str) -> AnyElement {
        let kind = self
            .result
            .as_ref()
            .and_then(|r| r.providers.iter().find(|p| p.host == host))
            .map(|p| p.kind.clone())
            .unwrap_or_default();
        source_control_icon(&kind, 16.)
    }

    /// `PullRequestFiltersMenu`'s count: every filter off its default.
    fn filter_count(&self) -> usize {
        let p = &self.prefs;
        let (_, typed) = self.typed();
        let menu = model::menu_view(&typed, &p.menu_filters());
        [
            p.state != "open",
            p.involvement != "all",
            p.host.is_some(),
            p.project_id.is_some(),
            menu.draft.is_some(),
            menu.review.is_some(),
            menu.checks.is_some(),
            menu.author.is_some(),
        ]
        .iter()
        .filter(|on| **on)
        .count()
            + menu.label_names().len()
    }

    fn render_group_header(&self, index: usize, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(group) = self.groups.get(index) else {
            return div().into_any_element();
        };
        let icon = match group.key {
            model::GroupKey::Authored => Lucide::PenLine,
            model::GroupKey::ReviewRequested => Lucide::Eye,
            model::GroupKey::Others => Lucide::Users,
        };
        let muted = theme.muted_foreground.opacity(0.7);
        h_flex()
            .pt(px(if index == 0 { 0. } else { 12. }))
            .px_3()
            .pb_1()
            .gap_2()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .child(lucide(icon).size(px(14.)).flex_none().text_color(muted))
            .child(div().flex_none().child(t(group.label)))
            .child(
                div()
                    .flex_none()
                    .text_color(theme.muted_foreground.opacity(0.5))
                    .child(group.entries.len().to_string()),
            )
            .child(div().flex_1().min_w(px(8.)).h_px().bg(theme.border))
            .into_any_element()
    }

    fn render_row(&self, group: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.groups.get(group).and_then(|g| g.entries.get(row)) else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let hosts = self.result.as_ref().map(|r| r.providers.as_slice()).unwrap_or(&[]);
        let show_provider = hosts.len() > 1;
        let (text, _) = self.typed();
        let matched_elsewhere = !text.is_empty() && model::score_match(entry, &text) <= 10;
        let (state_icon, state_tone, state_label) = state_glyph(entry, cx);
        let mut signals: Vec<AnyElement> = Vec::new();
        if entry.visibility.as_deref() == Some("private") {
            signals.push(
                lucide(Lucide::Lock)
                    .size(px(12.))
                    .text_color(theme.muted_foreground)
                    .into_any_element(),
            );
        }
        if let Some(checks) = &entry.checks_state {
            let (icon, tone_, label) = match checks.as_str() {
                "passing" => (Lucide::CircleCheck, tone(Tone::Open, cx), checks_passed as fn() -> String),
                "failing" => (Lucide::CircleX, tone(Tone::Destructive, cx), checks_failed as fn() -> String),
                _ => (Lucide::CircleDot, tone(Tone::Amber, cx), checks_pending as fn() -> String),
            };
            signals.push(
                div()
                    .id(SharedString::from(format!("checks-{}", entry.key())))
                    .flex()
                    .tooltip(super::lazy_tip(label))
                    .child(lucide(icon).size(px(14.)).text_color(tone_))
                    .into_any_element(),
            );
        }
        if let Some(decision) = &entry.review_decision {
            let (icon, color, label) = match decision.as_str() {
                "approved" => (Lucide::UserCheck, tone(Tone::Open, cx), review_approved as fn() -> String),
                "changes-requested" => (
                    Lucide::UserRoundX,
                    if theme.is_dark() {
                        Hsla::from(rgb(0xffb900)).opacity(0.8)
                    } else {
                        Hsla::from(rgb(0xe17100)).opacity(0.9)
                    },
                    review_changes as fn() -> String,
                ),
                _ => (Lucide::UserRound, theme.muted_foreground.opacity(0.6), review_awaiting as fn() -> String),
            };
            signals.push(
                div()
                    .id(SharedString::from(format!("review-{}", entry.key())))
                    .flex()
                    .tooltip(super::lazy_tip(label))
                    .child(lucide(icon).size(px(14.)).text_color(color))
                    .into_any_element(),
            );
        }
        let mut status: Vec<AnyElement> = Vec::new();
        if let Some(stack) = &entry.stack {
            // `PullRequestStackPopover`.
            let menu_id = format!("stack-{}", entry.key());
            let open_entry = entry.clone();
            let menu = menu_id.clone();
            status.push(
                h_flex()
                    .id(SharedString::from(format!("pr-stack-{}", entry.key())))
                    .relative()
                    .gap_1()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .tooltip({
                        let values = [stack.number, stack.position, stack.size].map(|n| n.to_string());
                        super::lazy_tip(move || {
                            t_text("View stack #{1}, layer {2} of {3}", &[&values[0], &values[1], &values[2]], None)
                        })
                    })
                    .child(lucide(Lucide::Layers).size(px(12.)))
                    .child(format!("{}/{}", stack.position, stack.size))
                    .child(self.menus.anchors.recorder(menu_id))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_stack(&menu, open_entry.clone(), cx);
                    }))
                    .into_any_element(),
            );
        }
        if entry.additions > 0 || entry.deletions > 0 {
            status.push(
                h_flex()
                    .gap_1()
                    .font_family(theme.mono_font_family.clone())
                    .child(
                        div()
                            .text_color(extra.success_foreground)
                            .child(format!("+{}", crate::model::usage::format_count(entry.additions as f64))),
                    )
                    .child(
                        div()
                            .text_color(extra.error_foreground)
                            .child(format!("-{}", crate::model::usage::format_count(entry.deletions as f64))),
                    )
                    .into_any_element(),
            );
        }
        let mut meta: Vec<AnyElement> = Vec::new();
        if matched_elsewhere {
            meta.push(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .h(px(16.))
                    .px_1()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border.opacity(0.6))
                    .text_size(px(10.))
                    .line_height(px(14.))
                    .child(lucide(Lucide::Search).size(px(12.)))
                    .child(t_jsx("matched in the description"))
                    .into_any_element(),
            );
        }
        if show_provider {
            meta.push(source_control_icon(&entry.provider, 12.));
        }
        let login = entry.author.as_ref().map_or("ghost", |a| a.login.as_str());
        let avatar_url = entry.author.as_ref().and_then(|a| a.avatar_url.clone());
        meta.push(
            h_flex()
                .min_w(px(14.))
                .max_w(px(160.))
                .gap_1()
                .child(crate::ui::avatar::avatar(login, avatar_url.as_deref(), 14., window, cx))
                .child(div().min_w_0().truncate().child(login.to_owned()))
                .into_any_element(),
        );
        meta.push(div().min_w_0().truncate().child(entry.repository.clone()).into_any_element());
        let shown_labels = entry.labels.len().min(3);
        for (index, label) in entry.labels.iter().take(shown_labels).enumerate() {
            let more = (index + 1 == shown_labels && entry.labels.len() > shown_labels)
                .then(|| format!("+{}", entry.labels.len() - shown_labels));
            meta.push(
                super::label_chip(&label.name, model::label_color(label.color.as_deref()), more, cx)
                    .into_any_element(),
            );
        }
        let conflict = entry.state == "open" && !entry.is_draft && entry.mergeability == "conflicting";
        let glyph = div()
            .relative()
            .w(px(16.))
            .flex_none()
            .self_start()
            .mt(px(3.))
            .child(
                div()
                    .id(SharedString::from(format!("state-{}", entry.key())))
                    .tooltip(super::lazy_tip(state_label))
                    .child(lucide(state_icon).size(px(16.)).text_color(state_tone)),
            )
            .when(conflict, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(-4.))
                        .bottom(px(-4.))
                        .child(
                            lucide(Lucide::TriangleAlert)
                                .size(px(12.))
                                .text_color(tone(Tone::Destructive, cx)),
                        ),
                )
            });
        let selected = self.selected(entry, cx);
        let open = entry.clone();
        let hover_key = entry.key();
        let closable = entry.state == "open";
        super::selected_row_frame(SharedString::from(format!("pr-{}", entry.key())), selected, cx)
            .child(glyph)
            .child(super::row_lines(
                self.row_number(entry, cx),
                &entry.title,
                signals,
                status,
                meta,
                &entry.updated_at,
                cx,
            ))
            .children(self.render_speed_actions(entry, cx))
            // A sweep that started on a Close button takes every open row it crosses.
            .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                if let Some(sweep) = this.sweep.as_mut()
                    && closable
                    && !sweep.contains(&hover_key)
                {
                    sweep.push(hover_key.clone());
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.select(&open, cx)))
            .into_any_element()
    }

    fn reference(entry: &Entry) -> crate::model::change_request::Reference {
        crate::model::change_request::Reference {
            project_id: entry.project_id.clone(),
            host: Some(entry.host.clone()),
            repository: entry.repository.clone(),
            number: entry.number,
        }
    }

    /// The row whose detail the open panel shows (`selected`).
    fn selected(&self, entry: &Entry, cx: &App) -> bool {
        let panel = crate::ui::right_panel::state(&self.stores, crate::state::PULL_REQUESTS_PANEL, cx);
        panel.is_open
            && matches!(
                panel.active(),
                Some(crate::model::right_panel::Surface::PullRequest { project_id, repository, number, .. })
                    if *project_id == entry.project_id
                        && *number == entry.number
                        && repository.eq_ignore_ascii_case(&entry.repository)
            )
    }

    /// `selectEntry`: the pull request's detail in the page's panel.
    fn select(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let reference = Self::reference(entry);
        let url = entry.url.clone();
        crate::ui::right_panel::update(&self.stores, crate::state::PULL_REQUESTS_PANEL, cx, |panel| {
            panel.open_pull_request(&reference, Some(&url))
        });
    }

    /// `pullRequestQuickActions`: what Shift offers on a row, among what its host can do.
    fn quick_actions(&self, entry: &Entry) -> Vec<&'static str> {
        let reported = self
            .result
            .as_ref()
            .and_then(|r| r.providers.iter().find(|p| p.host == entry.host))
            .and_then(|p| p.actions.clone());
        // `changeRequestActionsWhenUnreported`: GitHub's, from before servers reported them.
        let host: Vec<String> = reported.unwrap_or_else(|| {
            if entry.provider == "github" {
                ["close", "merge", "ready", "reopen"].map(String::from).to_vec()
            } else {
                Vec::new()
            }
        });
        let for_state: &[&'static str] = match (entry.state.as_str(), entry.is_draft) {
            ("merged", _) => &[],
            ("closed", _) => &["reopen"],
            (_, true) => &["close", "ready"],
            _ => &["close", "merge"],
        };
        for_state
            .iter()
            .copied()
            .filter(|a| host.iter().any(|h| h == a))
            .collect()
    }

    fn run_quick(&mut self, entry: &Entry, action: &'static str, cx: &mut Context<Self>) {
        let key = entry.key();
        if self.acting.contains_key(&key) {
            return;
        }
        self.acting.insert(key.clone(), action.to_owned());
        let reference = Self::reference(entry);
        let view = cx.entity().downgrade();
        let store = crate::ui::pull_request::store::store(cx);
        store.update(cx, |store, cx| {
            store.quick_action(
                &reference,
                action,
                true,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.acting.remove(&key);
                        this.fetch(false, cx);
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    /// `PullRequestSpeedActions`: shown while Shift is held or an action runs.
    fn render_speed_actions(&self, entry: &Entry, cx: &mut Context<Self>) -> Option<AnyElement> {
        let actions = self.quick_actions(entry);
        let key = entry.key();
        let sweeping = self.sweep.as_ref().is_some_and(|s| s.len() > 1 && s.contains(&key));
        let busy = self.acting.contains_key(&key) || sweeping;
        if actions.is_empty() || !(self.speed || busy) {
            return None;
        }
        let mut group = h_flex().flex_none().gap_1().pr_3();
        for action in actions {
            let (label, icon) = match action {
                "close" => (t_ctx("Close", "verb, close a pull request"), Lucide::GitPullRequestClosed),
                "merge" => (t_ctx("Merge", "verb, merge a pull request"), Lucide::GitMerge),
                "ready" => (t("Ready for review"), Lucide::GitPullRequestArrow),
                _ => (t("Reopen"), Lucide::GitPullRequestArrow),
            };
            let stacked_merge = action == "merge" && entry.stack.is_some();
            let enabled = !busy && !stacked_merge;
            let term = crate::model::change_request::term(&entry.provider).kind();
            let tooltip = if stacked_merge {
                t_with(
                    "Open this {term, select, mr {merge request} cr {change request} other {pull request}} to merge its stack",
                    &[("term", term)],
                )
            } else {
                match action {
                    "close" => t("Close immediately, or drag across rows to close several"),
                    "merge" => t("Merge immediately"),
                    "ready" => t("Ready for review immediately"),
                    _ => t("Reopen immediately"),
                }
            };
            let entry_click = entry.clone();
            let start_key = key.clone();
            group = group.child(
                crate::ui::pull_request::parts::xs_button(
                    SharedString::from(format!("pr-quick-{action}-{key}")),
                    None,
                    "",
                    if action == "close" {
                        crate::ui::dialog::Variant::DestructiveOutline
                    } else {
                        crate::ui::dialog::Variant::Outline
                    },
                    enabled,
                    cx,
                )
                .child(lucide(if busy { Lucide::LoaderCircle } else { icon }).size(px(12.)))
                .child(label)
                .tooltip(tip(tooltip))
                .when(action == "close" && enabled, |b| {
                    b.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.swept = false;
                            this.sweep = Some(vec![start_key.clone()]);
                            cx.notify();
                        }),
                    )
                })
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if std::mem::take(&mut this.swept) {
                            return;
                        }
                        this.run_quick(&entry_click, action, cx);
                    }))
                })
                .when(!enabled, |b| b.on_click(|_, _, cx| cx.stop_propagation())),
            );
        }
        Some(group.into_any_element())
    }

    /// The sweep's release: every crossed open row closes, and one toast says how it went.
    fn finish_sweep(&mut self, cx: &mut Context<Self>) {
        let Some(keys) = self.sweep.take() else { return };
        if keys.len() < 2 {
            cx.notify();
            return;
        }
        self.swept = true;
        let entries: Vec<Entry> = self
            .groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .filter(|e| keys.contains(&e.key()) && e.state == "open")
            .cloned()
            .collect();
        let total = entries.len();
        let done = Rc::new(std::cell::RefCell::new((0usize, 0usize)));
        let store = crate::ui::pull_request::store::store(cx);
        for entry in entries {
            let key = entry.key();
            self.acting.insert(key.clone(), "close".into());
            let reference = Self::reference(&entry);
            let (view, done) = (cx.entity().downgrade(), done.clone());
            store.update(cx, |store, cx| {
                store.quick_action(
                    &reference,
                    "close",
                    false,
                    move |ok, cx| {
                        let (closed, settled) = {
                            let mut tally = done.borrow_mut();
                            tally.1 += 1;
                            if ok {
                                tally.0 += 1;
                            }
                            *tally
                        };
                        let _ = view.update(cx, |this, cx| {
                            this.acting.remove(&key);
                            if settled == total {
                                let toast = if closed == total {
                                    crate::state::Toast::success(t_with(
                                        "{closed, plural, one {Closed {closed} pull request} other {Closed {closed} pull requests}}",
                                        &[("closed", &crate::i18n::number(closed))],
                                    ))
                                } else {
                                    crate::state::Toast::error(t_with(
                                        "Closed {closed} of {total} pull requests",
                                        &[("closed", &crate::i18n::number(closed)), ("total", &crate::i18n::number(total))],
                                    ))
                                };
                                this.stores.show_toast(toast, cx);
                                this.fetch(false, cx);
                            }
                            cx.notify();
                        });
                    },
                    cx,
                )
            });
        }
        cx.notify();
    }

    /// Opens a row's stack popover and reads the stack (`usePullRequestStack`).
    fn open_stack(&mut self, menu: &str, entry: Entry, cx: &mut Context<Self>) {
        self.menus.toggle(menu);
        if !self.menus.is_open(menu) {
            cx.notify();
            return;
        }
        let reply = self
            .stores
            .client
            .call_with_reply("pullRequests.stack", Self::reference(&entry).to_json());
        self.stack = Some((entry, None, None));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                if let Some((_, stack, error)) = this.stack.as_mut() {
                    match result {
                        Ok(value) => *stack = Some(value),
                        Err(message) => *error = Some(message),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `PullRequestStackHeader` and `PullRequestStackLayers`, top layer first.
    fn render_stack_menu(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let mut panel = menu_panel(240., cx);
        let Some((entry, stack, error)) = &self.stack else {
            return panel;
        };
        let number = stack
            .as_ref()
            .and_then(|s| s.get("number"))
            .and_then(Value::as_u64)
            .or(entry.stack.as_ref().map(|s| s.number))
            .unwrap_or(0);
        panel = panel.child(popup::label(t_text("Stack #{1}", &[&number.to_string()], None), cx));
        let layers = stack
            .as_ref()
            .filter(|s| !s.is_null())
            .and_then(|s| s.get("layers"))
            .and_then(Value::as_array)
            .cloned();
        let Some(layers) = layers else {
            let text = error.clone().unwrap_or_else(|| {
                if stack.is_some() {
                    t("This pull request is no longer in a stack.")
                } else {
                    t("Loading stack…")
                }
            });
            return panel.child(popup::label(text, cx));
        };
        for layer in layers.iter().rev() {
            let layer_number = layer.get("number").and_then(Value::as_u64).unwrap_or(0);
            let state = layer.get("state").and_then(Value::as_str).unwrap_or("open");
            let draft = layer.get("isDraft").and_then(Value::as_bool) == Some(true);
            let (icon, color) = crate::ui::pull_request::parts::state_glyph(
                crate::model::change_request::state_key(state, draft),
                cx,
            );
            let title = layer
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| layer.get("headBranch").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default();
            let current = layer_number == entry.number;
            let mut target = entry.clone();
            target.number = layer_number;
            target.url = target.url.rsplit_once('/').map_or(target.url.clone(), |(base, _)| format!("{base}/{layer_number}"));
            panel = panel.child(
                item(SharedString::from(format!("stack-layer-{layer_number}")), false, true, cx)
                    .child(icon.size(px(14.)).flex_none().text_color(color))
                    .child(div().flex_none().text_color(theme.muted_foreground).child(format!("#{layer_number}")))
                    .child(div().min_w_0().flex_1().truncate().child(title))
                    .when(current, |row| row.child(lucide(Lucide::Check).size(px(14.)).flex_none()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_menus(cx);
                        this.select(&target, cx);
                    })),
            );
        }
        let base = stack
            .as_ref()
            .and_then(|s| s.get("base"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        panel.child(popup::label(format!("↳ {base}"), cx))
    }

    /// The row's `#number`, whose context menu copies or opens the link (`openOnHostLabel`).
    fn row_number(&self, entry: &Entry, cx: &App) -> Stateful<Div> {
        let url = entry.url.clone();
        let provider = entry.provider.clone();
        let focus = self.focus.clone();
        super::row_number(format!("#{}", entry.number), cx)
            .id(SharedString::from(format!("pr-number-{}", entry.key())))
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                if !focus.contains_focused(window, cx) {
                    focus.focus(window, cx);
                }
                gpui_kit::component::native_menu::NativeMenu::from(Menu::new("").items(vec![
                    MenuItem::action(
                        t("Copy link"),
                        PullRequestLink {
                            url: url.clone(),
                            copy: true,
                        },
                    ),
                    MenuItem::action(
                        crate::model::change_request::open_on_host_label(&provider),
                        PullRequestLink {
                            url: url.clone(),
                            copy: false,
                        },
                    ),
                ]))
                .show(event.position, window, cx);
            })
    }

    fn render_more(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let can_grow = self
            .result
            .as_ref()
            .is_some_and(|r| !r.next_cursors.is_empty())
            || self.page_size < model::MAX_PAGE_SIZE;
        h_flex()
            .justify_center()
            .py_3()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .map(|d| {
                if self.pending {
                    d.child(
                        h_flex()
                            .gap_2()
                            .child(lucide(Lucide::LoaderCircle).size(px(14.)))
                            .child(if self.continuing {
                                t("Loading more")
                            } else {
                                t("Updating pull requests")
                            }),
                    )
                } else if can_grow {
                    d.child(
                        super::small_button("pr-load-more", None, t_jsx("Load more pull requests"), true, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.fetch(true, cx))),
                    )
                } else {
                    d.child(t_jsx("Narrow your search to find more pull requests."))
                }
            })
            .into_any_element()
    }

    /// What the page shows in place of rows: loading, unavailable, failed or empty.
    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (known, supported) = self.supported(cx);
        let query = self.prefs.query().to_owned();
        let searching = !query.is_empty() && (self.sent != query || self.pending);
        if !known || (self.pending && self.result.is_none()) {
            return super::ghost_list(7, Some(t("Loading pull requests…").into()), cx);
        }
        if !supported {
            return super::unavailable(
                t("Pull requests unavailable"),
                t("Update your T3 Code servers to browse pull requests."),
                None,
                Lucide::GitPullRequestArrow, window, cx);
        }
        if let Some(error) = self.error.clone() {
            let view = cx.entity().downgrade();
            return super::unavailable(
                t("Could not load pull requests"),
                error,
                Some((
                    self.pending,
                    Rc::new(move |_, cx| {
                        let _ = view.update(cx, |this, cx| this.fetch(false, cx));
                    }),
                )),
                Lucide::GitPullRequestArrow,
                window,
                cx,
            );
        }
        let projects = self.projects(cx);
        let refreshing = self.refreshing || self.pending;
        let check_again = |cx: &mut Context<Self>| {
            super::small_button(
                "pr-check-again",
                Some(Lucide::RefreshCw),
                if refreshing { t("Checking...") } else { t("Check again") },
                !refreshing,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
        };
        if projects.is_empty() {
            return super::empty()
                .child(super::branch_mark(cx))
                .child(super::empty_header(
                    t_jsx("No projects in this workspace"),
                    Some(t_jsx("Add a project, and the pull requests from its repository appear here.").into()), window, cx))
                .child(
                    crate::ui::dialog::button(
                        "pr-add-project",
                        Some(Lucide::Plus),
                        t_jsx("Add project"),
                        crate::ui::dialog::Variant::Primary,
                        cx,
                    )
                    .h(px(28.))
                    .on_click(|_, window, cx| crate::ui::add_project(window, cx)),
                )
                .into_any_element();
        }
        if searching {
            return super::ghost_list(
                5,
                Some(t_with("Searching every host for “{query}”", &[("query", &model::shown_query(&query))]).into()),
                cx,
            );
        }
        if !query.is_empty() {
            let clear = super::small_button("pr-clear-search", Some(Lucide::Search), t_jsx("Clear search"), true, cx)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                    this.set_query(String::new(), cx);
                }));
            return super::empty()
                .child(super::branch_mark(cx))
                .child(super::empty_header(
                    t_text("Nothing matches “{1}”", &[&model::shown_query(&query)], None),
                    Some(
                        t_jsx("The hosts were searched for it. Try fewer words, or search by number, author or branch.")
                            .into(),
                    ), window, cx))
                .child(h_flex().flex_wrap().justify_center().gap_2().child(clear).child(check_again(cx)))
                .into_any_element();
        }
        let menu = self.prefs.menu_filters();
        let filtered = !menu.is_empty()
            || self.prefs.state != "open"
            || self.prefs.involvement != "all"
            || self.prefs.project_id.is_some()
            || self.prefs.host.is_some();
        let can_load_more = self.result.as_ref().is_some_and(|r| r.truncated)
            && (self.result.as_ref().is_some_and(|r| !r.next_cursors.is_empty())
                || self.page_size < model::MAX_PAGE_SIZE);
        super::empty()
            .child(super::branch_mark(cx))
            .child(super::empty_header(
                if filtered { t("Nothing under these filters") } else { t("No pull requests") },
                Some(
                    if filtered {
                        t("Widen the state, involvement or project filter to see more.")
                    } else {
                        t("Pull requests from every project in this workspace appear here.")
                    }
                    .into(),
                ), window, cx))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .when(can_load_more, |d| {
                        d.child(
                            super::small_button(
                                "pr-load-more-empty",
                                None,
                                if self.pending { t("Loading...") } else { t("Load more pull requests") },
                                !self.pending,
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.fetch(true, cx))),
                        )
                    })
                    .child(check_again(cx)),
            )
            .into_any_element()
    }

    /// The projects this environment lists pull requests for (not the scratch one).
    fn projects(&self, cx: &App) -> Vec<(String, String)> {
        let scratch = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .get("scratchWorkspaceRoot")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.stores
            .shell
            .read(cx)
            .shell
            .projects
            .iter()
            .filter(|p| p.archived_at.is_none())
            .filter(|p| scratch.as_deref() != Some(p.workspace_root.as_str()))
            .map(|p| (p.id.clone(), p.title.clone()))
            .collect()
    }

    fn close_menus(&mut self, cx: &mut Context<Self>) {
        self.menus.close();
        cx.notify();
    }

    /// A radio menu over `options` (`PullRequestCompactFilterMenu`'s popup).
    #[allow(clippy::too_many_arguments)]
    fn radio_panel(
        &self,
        prefix: &'static str,
        options: Vec<super::Choice>,
        current: &str,
        indicator: bool,
        label: Option<String>,
        pick: super::Pick<Self>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let mut panel = menu_panel(160., cx);
        if let Some(label) = label {
            panel = panel.child(popup::label(label, cx));
        }
        for (index, (value, text, icon, unavailable)) in options.into_iter().enumerate() {
            let checked = value == current;
            let pick = pick.clone();
            let enabled = unavailable.is_none();
            panel = panel.child(
                item(SharedString::from(format!("{prefix}-{index}")), checked, enabled, cx)
                    .children(icon)
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .when_some(unavailable.clone(), |d, _| {
                        d.child(div().flex_none().child(format!("· {}", t_ctx("Unavailable", "filter option"))))
                    })
                    .when(indicator && checked, |d| {
                        d.child(lucide(Lucide::Check).size(px(14.)).flex_none().text_color(theme.foreground))
                    })
                    .when_some(unavailable, |d, why| d.tooltip(tip(why)))
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| pick(this, value.clone(), cx)))
                    }),
            );
        }
        panel
    }

    fn static_options(options: &[super::StaticOption]) -> Vec<super::Choice> {
        options
            .iter()
            .map(|(value, label, icon)| {
                (
                    (*value).to_owned(),
                    label(),
                    Some(option_icon(*icon).into_any_element()),
                    None,
                )
            })
            .collect()
    }

    fn host_options(&self) -> Vec<super::Choice> {
        let hosts = self.result.as_ref().map(|r| r.providers.clone()).unwrap_or_default();
        let mut options = vec![(
            String::new(),
            t_ctx("All", "all hosts"),
            Some(option_icon(Lucide::Plug2).into_any_element()),
            None,
        )];
        for host in &hosts {
            options.push((
                host.host.clone(),
                model::host_label(&hosts, host),
                Some(source_control_icon(&host.kind, 14.)),
                (!host.configured).then(|| {
                    host.detail
                        .clone()
                        .unwrap_or_else(|| t("This host could not be read."))
                }),
            ));
        }
        options
    }

    fn render_sort_menu(&self, cx: &mut Context<Self>) -> Div {
        self.radio_panel(
            "sort",
            Self::static_options(&SORT_OPTIONS),
            self.prefs.sort(),
            false,
            None,
            Rc::new(|this, value, cx| {
                this.update_prefs(|p| p.sort = Some(value), cx);
            }),
            cx,
        )
    }

    fn render_provider_menu(&self, cx: &mut Context<Self>) -> Div {
        let current = self.prefs.host.clone().unwrap_or_default();
        self.radio_panel(
            "provider",
            self.host_options(),
            &current,
            false,
            None,
            Rc::new(|this, value, cx| {
                this.update_prefs(|p| p.host = Some(value).filter(|v| !v.is_empty()), cx);
            }),
            cx,
        )
    }

    fn render_views_menu(&mut self, cx: &mut Context<Self>) -> Div {
        let (selected, modified) = match self.views.current(&self.prefs, |a, b| a.same_view(b)) {
            Some((view, modified)) => (Some(view.id), modified),
            None => (None, false),
        };
        let view = cx.entity().downgrade();
        let apply = {
            let view = view.clone();
            Rc::new(move |index: usize, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    let Some(saved) = this.views.list.get(index).cloned() else {
                        return;
                    };
                    this.views.selected = Some(saved.id.clone());
                    this.menus.close();
                    let prefs = saved.preferences.normalized();
                    this.update_prefs(|p| *p = prefs.clone(), cx);
                });
            })
        };
        let save = {
            let view = view.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.menus.close();
                    let name = if this.prefs.involvement == "reviewing" {
                        t("PRs Requesting My Review")
                    } else {
                        String::new()
                    };
                    this.views.open_editor(None, name, window, cx);
                    cx.notify();
                });
            })
        };
        let update = {
            let view = view.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    let prefs = this.prefs.clone();
                    this.views.update_selected(&prefs);
                    this.menus.close();
                    cx.notify();
                });
            })
        };
        let rename = {
            let view = view.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.menus.close();
                    let current = this
                        .views
                        .list
                        .iter()
                        .find(|v| Some(&v.id) == this.views.selected.as_ref())
                        .map(|v| (v.id.clone(), v.name.clone()));
                    if let Some((id, name)) = current {
                        this.views.open_editor(Some(id), name, window, cx);
                    }
                    cx.notify();
                });
            })
        };
        let delete = {
            let view = view.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.views.delete_selected();
                    this.menus.close();
                    cx.notify();
                });
            })
        };
        views::menu(
            &self.views.list,
            selected.as_deref(),
            modified,
            MenuActions {
                apply,
                save,
                update,
                rename,
                delete,
            },
            cx,
        )
    }

    /// `PullRequestFiltersMenu`: state and involvement, then author, labels, draft, review and
    /// checks, then host and project, each a submenu.
    fn render_filters_menu(&self, cx: &mut Context<Self>) -> Div {
        let (_, typed) = self.typed();
        let menu = model::menu_view(&typed, &self.prefs.menu_filters());
        let labels = menu.label_names();
        let hosts = self.host_options();
        let projects = self.projects(cx);
        let open = self.menus.sub.clone();
        let find = |options: &[super::StaticOption], value: &str| {
            options
                .iter()
                .find(|o| o.0 == value)
                .map(|o| ((o.1)(), o.2))
                .unwrap_or_else(|| (all_label(), Lucide::Layers))
        };
        let row = |sub: Sub, icon: Lucide, label: String, value: String, cx: &mut Context<Self>| {
            let id = sub.id();
            let is_open = open.as_deref() == Some(id);
            sub_trigger(SharedString::from(format!("filters-{id}")), icon, label, value, is_open, cx)
                .relative()
                .child(self.menus.anchors.recorder(format!("sub-{id}")))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && this.menus.sub.as_deref() != Some(id) {
                        this.menus.sub = Some(id.into());
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menus.sub = Some(id.into());
                    cx.notify();
                }))
        };
        let (state_label, state_icon) = find(&STATE_OPTIONS, &self.prefs.state);
        let (involvement_label, involvement_icon) = find(&INVOLVEMENT_OPTIONS, &self.prefs.involvement);
        let (draft_label, draft_icon) = find(&DRAFT_OPTIONS, menu.draft.as_deref().unwrap_or("all"));
        let (review_label, review_icon) = find(&REVIEW_OPTIONS, menu.review.as_deref().unwrap_or("all"));
        let (checks_label, checks_icon) = find(&CHECKS_OPTIONS, menu.checks.as_deref().unwrap_or("all"));
        let host_label = hosts
            .iter()
            .find(|o| Some(&o.0) == self.prefs.host.as_ref())
            .map(|o| o.1.clone())
            .unwrap_or_else(|| t_ctx("All", "all hosts"));
        let project_label = self
            .prefs
            .project_id
            .as_ref()
            .and_then(|id| projects.iter().find(|p| p.0 == *id))
            .map(|p| p.1.clone())
            .unwrap_or_else(|| t("All projects"));
        let mut panel = menu_panel(160., cx)
            .w(px(240.))
            .child(row(Sub::State, state_icon, t_ctx("State", "pull request filter"), state_label, cx))
            .child(row(Sub::Involvement, involvement_icon, t("Involvement"), involvement_label, cx))
            .child(popup::separator(cx))
            .child(row(
                Sub::Author,
                Lucide::UserRound,
                t_jsx("Author"),
                menu.author.clone().unwrap_or_else(|| t("Anyone")),
                cx,
            ))
            .child(row(
                Sub::Labels,
                Lucide::Tag,
                t_jsx("Labels"),
                if labels.is_empty() {
                    t_ctx("Any", "no label filter")
                } else {
                    t_with(
                        "{count, plural, one {{count} selected} other {{count} selected}}",
                        &[("count", &crate::i18n::number(labels.len()))],
                    )
                },
                cx,
            ))
            .child(row(Sub::Draft, draft_icon, t_ctx("Draft", "pull request filter"), draft_label, cx))
            .child(row(Sub::Review, review_icon, t_ctx("Review", "pull request filter"), review_label, cx))
            .child(row(Sub::Checks, checks_icon, t_ctx("Checks", "pull request filter"), checks_label, cx));
        if hosts.len() > 2 {
            panel = panel
                .child(popup::separator(cx))
                .child(row(Sub::Host, Lucide::Plug2, t_ctx("Host", "pull request filter"), host_label, cx));
        }
        panel
            .child(popup::separator(cx))
            .child(row(Sub::Project, Lucide::FolderGit2, t_ctx("Project", "pull request filter"), project_label, cx))
    }

    fn render_filter_sub(&self, sub: Sub, cx: &mut Context<Self>) -> AnyElement {
        let (_, typed) = self.typed();
        let menu = model::menu_view(&typed, &self.prefs.menu_filters());
        let set_filter = |key: &'static str| -> super::Pick<Self> {
            Rc::new(move |this: &mut Self, value: String, cx: &mut Context<Self>| {
                let (_, typed) = this.typed();
                let menu_filters = this.prefs.menu_filters();
                let mut next = model::menu_view(&typed, &menu_filters);
                let value = Some(value).filter(|v| v != "all");
                match key {
                    "draft" => next.draft = value,
                    "review" => next.review = value,
                    _ => next.checks = value,
                }
                this.apply_filters(next, cx);
            })
        };
        match sub {
            Sub::State => self
                .radio_panel(
                    "state",
                    Self::static_options(&STATE_OPTIONS),
                    &self.prefs.state,
                    true,
                    Some(t_ctx("State", "pull request filter")),
                    Rc::new(|this, value, cx| this.update_prefs(|p| p.state = value, cx)),
                    cx,
                )
                .into_any_element(),
            Sub::Involvement => self
                .radio_panel(
                    "involvement",
                    Self::static_options(&INVOLVEMENT_OPTIONS),
                    &self.prefs.involvement,
                    true,
                    Some(t("Involvement")),
                    Rc::new(|this, value, cx| this.update_prefs(|p| p.involvement = value, cx)),
                    cx,
                )
                .into_any_element(),
            Sub::Draft => self
                .radio_panel(
                    "draft",
                    Self::static_options(&DRAFT_OPTIONS),
                    menu.draft.as_deref().unwrap_or("all"),
                    true,
                    Some(t_ctx("Draft", "pull request filter")),
                    set_filter("draft"),
                    cx,
                )
                .into_any_element(),
            Sub::Review => self
                .radio_panel(
                    "review",
                    Self::static_options(&REVIEW_OPTIONS),
                    menu.review.as_deref().unwrap_or("all"),
                    true,
                    Some(t_ctx("Review", "pull request filter")),
                    set_filter("review"),
                    cx,
                )
                .into_any_element(),
            Sub::Checks => self
                .radio_panel(
                    "checks",
                    Self::static_options(&CHECKS_OPTIONS),
                    menu.checks.as_deref().unwrap_or("all"),
                    true,
                    Some(t_ctx("Checks", "pull request filter")),
                    set_filter("checks"),
                    cx,
                )
                .into_any_element(),
            Sub::Host => {
                let current = self.prefs.host.clone().unwrap_or_default();
                self.radio_panel(
                    "host",
                    self.host_options(),
                    &current,
                    true,
                    Some(t_ctx("Host", "pull request filter")),
                    Rc::new(|this, value, cx| {
                        this.update_prefs(|p| p.host = Some(value).filter(|v| !v.is_empty()), cx)
                    }),
                    cx,
                )
                .into_any_element()
            }
            Sub::Project => {
                let mut options = vec![(
                    "all".to_owned(),
                    t("All projects"),
                    Some(option_icon(Lucide::Layers).into_any_element()),
                    None,
                )];
                let errors = self.result.as_ref().map(|r| r.errors.clone()).unwrap_or_default();
                let mut projects = self.projects(cx);
                projects.sort_by_key(|(id, _)| errors.iter().any(|e| e.project_id == *id));
                for (id, title) in projects {
                    let unavailable = errors.iter().find(|e| e.project_id == id).map(|e| e.message.clone());
                    options.push((
                        id,
                        title.clone(),
                        Some(
                            crate::ui::widgets::project_badge(&title, 14., cx)
                                .flex_none()
                                .into_any_element(),
                        ),
                        unavailable,
                    ));
                }
                let current = self.prefs.project_id.clone().unwrap_or_else(|| "all".into());
                self.radio_panel(
                    "project",
                    options,
                    &current,
                    true,
                    Some(t_ctx("Project", "pull request filter")),
                    Rc::new(|this, value, cx| {
                        this.update_prefs(|p| p.project_id = Some(value).filter(|v| v != "all"), cx)
                    }),
                    cx,
                )
                .into_any_element()
            }
            Sub::Author => self.render_author_sub(&menu, cx),
            Sub::Labels => self.render_label_sub(&menu, cx),
        }
    }

    /// The menu's filters changed: a typed qualifier the pick replaces leaves the query.
    fn apply_filters(&mut self, next: Filters, cx: &mut Context<Self>) {
        let query = self.prefs.query().to_owned();
        let (new_query, filters) = model::apply_filter_change(&query, &self.prefs.menu_filters(), &next);
        if new_query != query {
            self.sent = new_query.clone();
        }
        self.update_prefs(
            |p| {
                if new_query != query {
                    p.q = Some(new_query.clone());
                }
                p.draft = filters.draft.clone();
                p.review = filters.review.clone();
                p.checks = filters.checks.clone();
                p.author = filters.author.clone();
                p.labels = filters
                    .labels
                    .as_ref()
                    .map(|groups| groups.iter().flatten().cloned().collect());
            },
            cx,
        );
    }

    fn picker_search(&self, state: &Entity<InputState>, cx: &App) -> Div {
        let theme = cx.theme();
        div().px_2().pt(px(6.)).pb_1().child(
            h_flex()
                .relative()
                .pb(px(6.))
                .border_b_1()
                .border_color(theme.border.opacity(0.7))
                .child(
                    lucide(Lucide::Search)
                        .size(px(16.))
                        .flex_none()
                        .text_color(theme.muted_foreground.opacity(0.55)),
                )
                .child(
                    div().flex_1().min_w_0().pl_1().child(
                        input::Input::new(state)
                            .appearance(false)
                            .h(px(26.))
                            .px_0()
                            .text_size(px(14.)),
                    ),
                ),
        )
    }

    fn render_author_sub(&self, menu: &Filters, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (authors, _) = self.facets();
        let query = self.author_search.read(cx).value().to_lowercase();
        let value = menu.author.clone();
        let login = value.as_deref().map(str::to_lowercase).unwrap_or_default();
        let mut choices: Vec<AuthorFacet> = authors
            .iter()
            .filter(|f| {
                query.is_empty()
                    || f.actor.login.to_lowercase().contains(&query)
                    || f.actor.name.as_deref().is_some_and(|n| n.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        for actor in &self.hosted_authors {
            if !choices.iter().any(|c| c.actor.login.eq_ignore_ascii_case(&actor.login)) {
                choices.push(AuthorFacet {
                    actor: actor.clone(),
                    count: 0,
                    merged: 0,
                });
            }
        }
        if let Some(value) = &value
            && !choices.iter().any(|c| c.actor.login.eq_ignore_ascii_case(value))
        {
            choices.insert(
                0,
                AuthorFacet {
                    actor: model::Actor {
                        login: value.clone(),
                        ..Default::default()
                    },
                    count: 0,
                    merged: 0,
                },
            );
        }
        choices.truncate(30);
        let mut panel = menu_panel(200., cx)
            .max_h(px(360.))
            .child(self.picker_search(&self.author_search, cx))
            .child(
                item("author-anyone", value.is_none(), true, cx)
                    .child(option_icon(Lucide::Layers))
                    .child(t_jsx("Anyone"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let mut next = this.menu_filters_view();
                        next.author = None;
                        this.apply_filters(next, cx);
                    })),
            );
        if choices.is_empty() {
            panel = panel.child(item("author-none", false, false, cx).child(t("No authors found")));
        }
        for (index, choice) in choices.into_iter().enumerate() {
            let checked = choice.actor.login.to_lowercase() == login;
            let pick = choice.actor.login.clone();
            panel = panel.child(
                item(SharedString::from(format!("author-{index}")), checked, true, cx)
                    .child(super::avatar(&choice.actor.login, 16., cx))
                    .child(div().flex_1().min_w_0().truncate().child(choice.actor.login.clone()))
                    .when(choice.merged > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(t_with(
                                    "{count, plural, one {{count} merge loaded} other {{count} merges loaded}}",
                                    &[("count", &crate::i18n::number(choice.merged))],
                                )),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = this.menu_filters_view();
                        next.author = (!pick.eq_ignore_ascii_case(next.author.as_deref().unwrap_or("")))
                            .then(|| pick.clone())
                            .or(next.author.clone());
                        this.apply_filters(next, cx);
                    })),
            );
        }
        panel.into_any_element()
    }

    fn render_label_sub(&self, menu: &Filters, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (_, labels) = self.facets();
        let query = self.label_search.read(cx).value().to_lowercase();
        let selected = menu.label_names();
        let mut choices: Vec<LabelFacet> = labels
            .iter()
            .filter(|f| query.is_empty() || f.name.to_lowercase().contains(&query))
            .cloned()
            .collect();
        for label in &self.hosted_labels {
            if !choices.iter().any(|c| c.name.eq_ignore_ascii_case(&label.name)) {
                choices.push(LabelFacet {
                    name: label.name.clone(),
                    color: label.color.clone(),
                    count: 0,
                });
            }
        }
        for name in selected.iter().rev() {
            if !choices.iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
                choices.insert(
                    0,
                    LabelFacet {
                        name: name.clone(),
                        color: None,
                        count: 0,
                    },
                );
            }
        }
        let mut panel = menu_panel(200., cx)
            .max_h(px(360.))
            .child(self.picker_search(&self.label_search, cx));
        if choices.is_empty() {
            panel = panel.child(item("label-none", false, false, cx).child(t("No labels found")));
        }
        for (index, choice) in choices.into_iter().enumerate() {
            let checked = selected.iter().any(|s| s.eq_ignore_ascii_case(&choice.name));
            let name = choice.name.clone();
            let dot = model::label_color(choice.color.as_deref())
                .map(|hex| Hsla::from(rgb(hex)))
                .unwrap_or(theme.muted_foreground);
            panel = panel.child(
                item(SharedString::from(format!("label-{index}")), false, true, cx)
                    .child(check_slot(checked, cx))
                    .child(div().size(px(10.)).flex_none().rounded_full().bg(dot))
                    .child(div().flex_1().min_w_0().truncate().child(choice.name.clone()))
                    .when(choice.count > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(choice.count.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = this.menu_filters_view();
                        let mut names = next.label_names();
                        if names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                            names.retain(|n| !n.eq_ignore_ascii_case(&name));
                        } else {
                            names.push(name.clone());
                        }
                        names.truncate(10);
                        next.labels = (!names.is_empty())
                            .then(|| names.into_iter().map(|n| vec![n]).collect());
                        this.apply_filters(next, cx);
                    })),
            );
        }
        panel.into_any_element()
    }

    fn menu_filters_view(&self) -> Filters {
        let (_, typed) = self.typed();
        model::menu_view(&typed, &self.prefs.menu_filters())
    }

    fn facets(&self) -> (Vec<AuthorFacet>, Vec<LabelFacet>) {
        self.result
            .as_ref()
            .map(|r| model::facets(&r.entries, &self.prefs.state))
            .unwrap_or_default()
    }

    fn render_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.menus.open.clone()?;
        let target = self.menus.anchors.get(&open)?;
        let (panel, align_end): (AnyElement, bool) = match open.as_ref() {
            "sort" => (self.render_sort_menu(cx).into_any_element(), false),
            "filters" => (self.render_filters_menu(cx).into_any_element(), true),
            "views" => (self.render_views_menu(cx).into_any_element(), false),
            "provider" => (self.render_provider_menu(cx).into_any_element(), false),
            "c-state" => (
                self.radio_panel(
                    "c-state",
                    Self::static_options(&STATE_OPTIONS),
                    &self.prefs.state,
                    false,
                    None,
                    Rc::new(|this, value, cx| this.update_prefs(|p| p.state = value, cx)),
                    cx,
                )
                .into_any_element(),
                false,
            ),
            "c-involvement" => (
                self.radio_panel(
                    "c-involvement",
                    Self::static_options(&INVOLVEMENT_OPTIONS),
                    &self.prefs.involvement,
                    false,
                    None,
                    Rc::new(|this, value, cx| this.update_prefs(|p| p.involvement = value, cx)),
                    cx,
                )
                .into_any_element(),
                false,
            ),
            "c-host" => (self.render_provider_menu(cx).into_any_element(), false),
            stack if stack.starts_with("stack-") => (self.render_stack_menu(cx).into_any_element(), false),
            _ => return None,
        };
        let view = cx.entity().downgrade();
        let layer = menu_layer(
            target,
            align_end,
            panel,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| this.close_menus(cx));
            },
            window,
        );
        let sub = (open.as_ref() == "filters")
            .then(|| self.menus.sub.clone())
            .flatten()
            .and_then(|sub| {
                let which = [
                    Sub::State,
                    Sub::Involvement,
                    Sub::Author,
                    Sub::Labels,
                    Sub::Draft,
                    Sub::Review,
                    Sub::Checks,
                    Sub::Host,
                    Sub::Project,
                ]
                .into_iter()
                .find(|s| s.id() == sub.as_ref())?;
                let row = self.menus.anchors.get(&format!("sub-{}", which.id()))?;
                Some(submenu_layer(row, self.render_filter_sub(which, cx)).into_any_element())
            });
        Some(div().child(layer).children(sub).into_any_element())
    }
}

/// A pick from a pull request number's context menu (`showPullRequestLinkContextMenu`).
#[derive(Clone, PartialEq, Action)]
#[action(namespace = t3, no_json)]
pub struct PullRequestLink {
    pub url: String,
    pub copy: bool,
}

/// The host's mark: GitHub's and GitLab's artwork, else the pull request glyph.
pub fn source_control_icon(kind: &str, size: f32) -> AnyElement {
    match kind {
        "github" => svg()
            .path("app-icons/GitHub.svg")
            .size(px(size))
            .flex_none()
            .text_color(rgb(0x6e7681))
            .into_any_element(),
        "gitlab" => svg()
            .path("app-icons/GitLab.svg")
            .size(px(size))
            .flex_none()
            .text_color(rgb(0xe24329))
            .into_any_element(),
        _ => lucide(Lucide::GitPullRequestArrow)
            .size(px(size))
            .flex_none()
            .into_any_element(),
    }
}

/// `resolvePullRequestState`: open drafts wear the draft glyph.
fn state_glyph(entry: &Entry, cx: &App) -> (Lucide, Hsla, fn() -> String) {
    match (entry.state.as_str(), entry.is_draft) {
        ("open", true) => (Lucide::GitPullRequestDraft, tone(Tone::Draft, cx), || t_ctx("Draft", "pull request state")),
        ("open", false) => (Lucide::GitPullRequestArrow, tone(Tone::Open, cx), || t_ctx("Open", "pull request state")),
        ("merged", _) => (Lucide::GitMerge, tone(Tone::Merged, cx), || t_ctx("Merged", "pull request state")),
        _ => (Lucide::GitPullRequestClosed, tone(Tone::Closed, cx), || t_ctx("Closed", "pull request state")),
    }
}

fn checks_passed() -> String {
    t("All checks have passed")
}

fn checks_failed() -> String {
    t("Some checks were not successful")
}

fn checks_pending() -> String {
    t("Some checks haven't completed yet")
}

fn review_approved() -> String {
    t_ctx("Approved", "review decision")
}

fn review_changes() -> String {
    t("Changes requested")
}

fn review_awaiting() -> String {
    t("Awaiting review")
}

impl Render for PullRequestsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let has_rows = self.shown_count() > 0;
        // The list notifies this view as it scrolls, so the header follows the scrolled-to item.
        let condensed = has_rows && self.list.logical_scroll_top().item_ix > 0;
        if condensed != self.condensed {
            self.condensed = condensed;
            if !condensed {
                self.search_open = false;
            }
        }
        let view = cx.entity().downgrade();
        let body: AnyElement = if has_rows {
            list(self.list.clone(), move |index, window, cx| {
                view.upgrade()
                    .map(|view| view.update(cx, |this, cx| this.render_line(index, window, cx)))
                    .unwrap_or_else(|| div().into_any_element())
            })
            .size_full()
            .into_any_element()
        } else {
            let toolbar = self.render_toolbar(window, cx).into_any_element();
            let body = self.render_body(window, cx);
            div()
                .id("pr-page-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(
                    v_flex()
                        .min_h_full()
                        .w_full()
                        .items_center()
                        .px(px(PAGE_GUTTER))
                        .child(
                            v_flex()
                                .flex_1()
                                .w_full()
                                .max_w(px(PAGE_MAX - 48.))
                                .pt_6()
                                .pb(px(48.))
                                .child(toolbar)
                                .child(v_flex().flex_1().child(body)),
                        ),
                )
                .into_any_element()
        };
        super::sync_placeholder(&self.search, t("Search pull requests, or label:bug"), window, cx);
        super::sync_placeholder(&self.author_search, t("Search authors"), window, cx);
        super::sync_placeholder(&self.label_search, t("Search labels"), window, cx);
        let menus = self.render_menus(window, cx);
        let dialog = self.views.editor.as_ref().map(|editor| {
            let view = cx.entity().downgrade();
            let cancel = {
                let view = view.clone();
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| {
                        this.views.editor = None;
                        cx.notify();
                    });
                }) as crate::ui::dialog::Handler
            };
            let save = Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    let prefs = this.prefs.clone();
                    this.views.save(&prefs, cx);
                    cx.notify();
                });
            }) as crate::ui::dialog::Handler;
            views::dialog(Kind::PullRequest, editor, self.views.name_error(cx), cancel, save, cx)
        });
        v_flex()
            .id("pull-requests-page")
            .key_context("PullRequestsPage")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(theme.background)
            .on_action(cx.listener(|_, action: &PullRequestLink, _, cx| {
                if action.copy {
                    cx.write_to_clipboard(ClipboardItem::new_string(action.url.clone()));
                } else {
                    cx.open_url(&action.url);
                }
            }))
            // `registerPullRequestsEscapeCommand`: an Escape nothing else claims leaves the page.
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                this.escape(window, cx);
            }))
            // `PullRequestSpeedModeProvider`: Shift alone shows the rows' quick actions.
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                let m = event.modifiers;
                let speed = m.shift && !m.platform && !m.control && !m.alt;
                if speed != this.speed {
                    this.speed = speed;
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if this.sweep.is_some() {
                    this.finish_sweep(cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let modifiers = event.keystroke.modifiers;
                if key == "escape" {
                    cx.stop_propagation();
                    this.escape(window, cx);
                } else if key == "f"
                    && (modifiers.platform || modifiers.control)
                    && !modifiers.shift
                    && !modifiers.alt
                {
                    cx.stop_propagation();
                    this.search.update(cx, |state, cx| {
                        state.focus(window, cx);
                        state.select_all(window, cx);
                    });
                }
            }))
            .child(if self.condensed {
                self.render_condensed_header(cx)
            } else {
                super::header("pull-requests-header", t("Pull requests"), t("Select a pull request first"), &self.stores, cx)
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(body)
                    .when(has_rows, |d| d.child(crate::ui::widgets::scrollbar("pr-scrollbar", &self.list, cx))),
            )
            .children(menus)
            .children(dialog)
    }
}
