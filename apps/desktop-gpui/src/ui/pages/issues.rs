//! The Issues page (`IssuesPage.tsx`, `IssueRow.tsx`, `IssueListFilterPickers.tsx`): every
//! tracker's issues from `issues.list`, grouped per tracker account.

use super::views::{self, Kind, MenuActions, SavedViews};
use super::{
    Menus, PAGE_GUTTER, PAGE_MAX, Tone, check_slot, item, menu_layer, menu_panel, option_icon,
    sub_trigger, submenu_layer, tone,
};
use crate::model::issues::{self as model, Group, ListPrefs, Page as IssuePage};
use crate::model::page_prefs::{self, ISSUE_PREFERENCES, ISSUE_VIEWS};
use crate::model::pull_requests::label_color;
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::state::{Page, Route, Stores};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;
use std::time::{Duration, Instant};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);
const LIVE_MIN: Duration = Duration::from_secs(10);
const LIVE_INTERVAL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Toolbar,
    Warning,
    Header(usize),
    Note(usize),
    Error(usize, usize),
    Row(usize, usize),
    More(usize),
}

fn all_label() -> String {
    t_ctx("All", "issue filter")
}

const STATE_OPTIONS: [super::StaticOption; 3] = [
    ("open", || t_ctx("Open", "issue state"), Lucide::CircleDot),
    ("closed", || t_ctx("Closed", "issue state"), Lucide::CircleCheck),
    ("all", all_label, Lucide::Layers),
];
const INVOLVEMENT_OPTIONS: [super::StaticOption; 4] = [
    ("all", || t_ctx("Everyone", "issue filter"), Lucide::Users),
    ("assigned", || t("Assigned to me"), Lucide::UserCheck),
    ("authored", || t("Opened by me"), Lucide::PenLine),
    ("mentioned", || t("Mentioning me"), Lucide::AtSign),
];
const SORT_OPTIONS: [super::StaticOption; 2] = [
    ("updated", || t("Recently updated"), Lucide::Clock),
    ("created", || t_ctx("Newest", "sort order"), Lucide::CalendarArrowDown),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sub {
    State,
    Involvement,
    Projects,
    Labels,
    Assignee,
}

impl Sub {
    fn id(self) -> &'static str {
        match self {
            Self::State => "state",
            Self::Involvement => "involvement",
            Self::Projects => "projects",
            Self::Labels => "labels",
            Self::Assignee => "assignee",
        }
    }
}

/// `IssueCandidates` merged across the listed scopes: labels (name, color, description), people
/// (login, name), and whether a tracker held more than it sent.
type Candidates = (Vec<(String, Option<String>, Option<String>)>, Vec<(String, Option<String>)>, bool);

pub struct IssuesView {
    stores: Stores,
    pub focus: FocusHandle,
    search: Entity<InputState>,
    label_search: Entity<InputState>,
    people_search: Entity<InputState>,
    prefs: ListPrefs,
    /// The debounced text the trackers are asked to match.
    query: String,
    debounce: Option<Task<()>>,
    page: Option<IssuePage>,
    page_key: String,
    pending: bool,
    request: u64,
    error: Option<String>,
    loading_more: bool,
    candidates: Option<Candidates>,
    candidates_pending: bool,
    groups: Vec<Group>,
    lines: Vec<Line>,
    list: ListState,
    menus: Menus,
    views: SavedViews<ListPrefs>,
    loaded_at: Option<Instant>,
    shown: bool,
    _live: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl IssuesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let prefs = page_prefs::read::<ListPrefs>(ISSUE_PREFERENCES)
            .unwrap_or_default()
            .normalized();
        let query = prefs.q.clone().unwrap_or_default();
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("Search issues"))
                .default_value(query.clone())
        });
        let label_search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search labels")));
        let people_search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search people")));
        let subscriptions = vec![
            cx.subscribe(&search, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    this.set_query(text, false, cx);
                }
                InputEvent::PressEnter { .. } => {
                    let text = state.read(cx).value().to_string();
                    this.set_query(text, true, cx);
                }
                _ => {}
            }),
            cx.subscribe(&label_search, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe(&people_search, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.observe(&stores.config, |this, _, cx| {
                if this.shown && this.page.is_none() && !this.pending && this.supported(cx) {
                    this.fetch(false, cx);
                }
                cx.notify()
            }),
            cx.observe(&stores.shell, |this, _, cx| this.rebuild(cx)),
            // The row the panel shows is highlighted.
            cx.observe(&stores.layout, |_, _, cx| cx.notify()),
            cx.observe(&stores.nav, |this, nav, cx| {
                let shown = *nav.read(cx).view() == Route::Page(Page::Issues);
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
        let mut this = Self {
            stores,
            focus: cx.focus_handle(),
            search,
            label_search,
            people_search,
            query: query.trim().to_owned(),
            prefs,
            debounce: None,
            page: None,
            page_key: String::new(),
            pending: false,
            request: 0,
            error: None,
            loading_more: false,
            candidates: None,
            candidates_pending: false,
            groups: Vec::new(),
            lines: vec![Line::Toolbar],
            list: ListState::new(1, ListAlignment::Top, px(600.)),
            menus: Menus::default(),
            views: SavedViews::load(ISSUE_VIEWS, Kind::Issue),
            loaded_at: None,
            shown: false,
            _live: None,
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    fn arrive(&mut self, cx: &mut Context<Self>) {
        let stale = self.loaded_at.is_none_or(|at| at.elapsed() >= LIVE_MIN);
        if self.page.is_none() || (stale && !self.pending) {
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

    /// Escape closes the name dialog, then an open menu, then clears a typed query.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.views.editor.take().is_some() {
            cx.notify();
            return true;
        }
        if self.menus.open.is_some() {
            self.close_menus(cx);
            return true;
        }
        let query = self.prefs.q.clone().unwrap_or_default();
        if self.search.read(cx).focus_handle(cx).is_focused(window) && !query.is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            self.set_query(String::new(), true, cx);
            return true;
        }
        false
    }

    fn supported(&self, cx: &App) -> bool {
        self.stores.config.read(cx).config.capability("issues")
    }

    /// Hidden projects this environment still has, as `excludeProjectIds`.
    fn hidden_ids(&self, cx: &App) -> Vec<String> {
        let projects = &self.stores.shell.read(cx).shell.projects;
        self.prefs
            .hide_projects
            .iter()
            .flatten()
            .map(|(_, id)| id.clone())
            .filter(|id| projects.iter().any(|p| p.id == *id) || projects.is_empty())
            .collect()
    }

    fn every_project_hidden(&self, cx: &App) -> bool {
        let projects = self.projects(cx);
        !projects.is_empty() && projects.iter().all(|(id, _)| self.prefs.hidden(id))
    }

    fn projects(&self, cx: &App) -> Vec<(String, String)> {
        self.stores
            .shell
            .read(cx)
            .shell
            .projects
            .iter()
            .filter(|p| p.archived_at.is_none())
            .map(|p| (p.id.clone(), p.title.clone()))
            .collect()
    }

    fn input(&self, cx: &App) -> Value {
        self.prefs.list_input(&self.query, &self.hidden_ids(cx))
    }

    fn set_query(&mut self, text: String, now: bool, cx: &mut Context<Self>) {
        self.update_prefs(|p| p.q = Some(text.clone()), cx);
        let query = text.trim().to_owned();
        if now {
            self.debounce = None;
            self.send(query, cx);
            return;
        }
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.send(query, cx));
        }));
    }

    fn send(&mut self, query: String, cx: &mut Context<Self>) {
        if query != self.query {
            self.query = query;
            self.fetch(false, cx);
        }
        self.rebuild(cx);
    }

    fn update_prefs(&mut self, change: impl FnOnce(&mut ListPrefs), cx: &mut Context<Self>) {
        let before = self.input(cx);
        change(&mut self.prefs);
        self.prefs = self.prefs.normalized();
        page_prefs::write(ISSUE_PREFERENCES, &self.prefs);
        if self.input(cx) != before {
            self.fetch(false, cx);
        }
        self.rebuild(cx);
    }

    /// `issues.list` for the page's filters; `refresh` also refreshes tracker metadata.
    fn fetch(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if self.every_project_hidden(cx) {
            self.page = None;
            self.pending = false;
            self.rebuild(cx);
            return;
        }
        let mut input = self.input(cx);
        if refresh {
            input["refresh"] = json!(true);
        }
        let key = self.input(cx).to_string();
        self.request += 1;
        let request = self.request;
        self.pending = true;
        let reply = self.stores.client.call_with_reply("issues.list", input);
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
                        this.page = Some(IssuePage::parse(&value));
                        this.page_key = key;
                        this.error = None;
                    }
                    Ok(Err(error)) => this.error = Some(error),
                    Err(_) => this.error = Some("The server did not answer.".into()),
                }
                this.rebuild(cx);
            });
        })
        .detach();
        self.rebuild(cx);
    }

    /// One tracker group's "Load more": carries on that host's scopes only.
    fn load_more(&mut self, host: String, cx: &mut Context<Self>) {
        let Some(page) = self.page.clone() else { return };
        let cursors = page.cursors_for_host(&host);
        if cursors.is_empty() || self.loading_more {
            return;
        }
        self.loading_more = true;
        let mut input = self.input(cx);
        input["cursors"] = Value::Object(cursors.clone());
        let reply = self.stores.client.call_with_reply("issues.list", input);
        let key = self.page_key.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.loading_more = false;
                if this.page_key != key {
                    return;
                }
                if let Some(held) = &this.page {
                    let next = match &result {
                        Ok(Ok(value)) => held.continued(Ok(value), &cursors),
                        Ok(Err(error)) => held.continued(Err(error.clone()), &cursors),
                        Err(_) => held.continued(Err(t("The next page failed.")), &cursors),
                    };
                    this.page = Some(next);
                }
                this.rebuild(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// `useIssueFilterCandidates`: the labels and people the listed scopes offer, read when the
    /// Filters menu opens.
    fn read_candidates(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        let scopes: Vec<Value> = page
            .scopes
            .clone()
            .unwrap_or_else(|| {
                page.entries
                    .iter()
                    .map(|e| json!({"projectId": e.project_id, "tracker": e.tracker, "host": e.host, "scope": e.scope}))
                    .collect()
            })
            .into_iter()
            .filter(|scope| {
                page.trackers.iter().any(|t| {
                    t.configured
                        && Some(t.tracker.as_str()) == scope.get("tracker").and_then(Value::as_str)
                        && scope
                            .get("host")
                            .and_then(Value::as_str)
                            .is_some_and(|h| h.eq_ignore_ascii_case(&t.host))
                })
            })
            .take(20)
            .collect();
        if scopes.is_empty() {
            self.candidates = Some((Vec::new(), Vec::new(), false));
            return;
        }
        self.candidates_pending = true;
        let replies: Vec<_> = scopes
            .into_iter()
            .map(|scope| self.stores.client.call_with_reply("issues.candidates", scope))
            .collect();
        cx.spawn(async move |this, cx| {
            let mut labels: Vec<(String, Option<String>, Option<String>)> = Vec::new();
            let mut people: Vec<(String, Option<String>)> = Vec::new();
            let mut truncated = false;
            for reply in replies {
                if let Ok(Ok(value)) = reply.recv().await {
                    for label in value.get("labels").and_then(Value::as_array).into_iter().flatten() {
                        let Some(name) = label.get("name").and_then(Value::as_str) else { continue };
                        if !labels.iter().any(|l| l.0 == name) {
                            labels.push((
                                name.to_owned(),
                                label.get("color").and_then(Value::as_str).map(str::to_owned),
                                label.get("description").and_then(Value::as_str).map(str::to_owned),
                            ));
                        }
                    }
                    for person in value.get("assignees").and_then(Value::as_array).into_iter().flatten() {
                        let Some(login) = person.get("login").and_then(Value::as_str) else { continue };
                        if !people.iter().any(|p| p.0 == login) {
                            people.push((
                                login.to_owned(),
                                person.get("name").and_then(Value::as_str).map(str::to_owned),
                            ));
                        }
                    }
                    truncated |= value.get("truncated").and_then(Value::as_bool) == Some(true);
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.candidates_pending = false;
                this.candidates = Some((labels, people, truncated));
                cx.notify();
            });
        })
        .detach();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let prefs = self.prefs.clone();
        let groups = self
            .page
            .as_ref()
            .map(|page| {
                model::group(
                    page,
                    &self.query,
                    prefs.order.as_deref().unwrap_or("updated"),
                    &|id| prefs.hidden(id),
                    prefs.host.as_deref(),
                )
            })
            .unwrap_or_default();
        let mut lines = vec![Line::Toolbar];
        if !groups.is_empty() && !self.every_project_hidden(cx) {
            if self.error.is_some() {
                lines.push(Line::Warning);
            }
            for (index, group) in groups.iter().enumerate() {
                lines.push(Line::Header(index));
                let configured = group.tracker.configured;
                if !configured {
                    lines.push(Line::Note(index));
                }
                lines.extend((0..group.errors.len()).map(|e| Line::Error(index, e)));
                if configured && group.rows.is_empty() && group.errors.is_empty() {
                    lines.push(Line::Note(index));
                }
                lines.extend((0..group.rows.len()).map(|row| Line::Row(index, row)));
                if group.more {
                    lines.push(Line::More(index));
                }
            }
        }
        if lines != self.lines {
            self.list.splice(0..self.lines.len(), lines.len());
        }
        self.lines = lines;
        self.groups = groups;
        cx.notify();
    }

    fn menu_trigger(&self, id: &'static str, element: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.menus.is_open(id);
        let accent = cx.theme().accent;
        element
            .relative()
            .when(open, |d| d.bg(accent.opacity(0.5)))
            .child(self.menus.anchors.recorder(id))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.menus.toggle(id);
                if this.menus.is_open("filters") {
                    this.label_search.update(cx, |s, cx| s.set_value("", window, cx));
                    this.people_search.update(cx, |s, cx| s.set_value("", window, cx));
                    this.read_candidates(cx);
                }
                cx.notify();
            }))
    }

    fn filter_count(&self) -> usize {
        let p = &self.prefs;
        [
            p.status != "open",
            p.who != "all",
            p.hide_projects.as_ref().is_some_and(|h| !h.is_empty()),
            p.assignee.is_some(),
        ]
        .iter()
        .filter(|on| **on)
        .count()
            + p.label.as_ref().map_or(0, Vec::len)
    }

    fn host_options(&self) -> Vec<(String, String, Option<String>, String)> {
        let trackers = self.page.as_ref().map(|p| p.trackers.clone()).unwrap_or_default();
        model::host_options(&trackers, self.prefs.host.as_deref())
    }

    fn render_toolbar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.prefs.q.clone().unwrap_or_default();
        let busy = typed.trim() != self.query || (!self.query.is_empty() && self.pending);
        let filters = self.filter_count();
        let (view, modified) = match self.views.current(&self.prefs, |a, b| a.same_view(b)) {
            Some((view, modified)) => (Some(view.name), modified),
            None => (None, false),
        };
        let hosts = self.host_options();
        let sort = self.menu_trigger(
            "sort",
            super::toolbar_button("issues-sort", Lucide::ArrowDownUp, t_ctx("Sort", "verb, button that sorts a list"), cx)
                .tooltip(tip(t("Sort issues"))),
            cx,
        );
        let filters_button = self.menu_trigger(
            "filters",
            super::toolbar_button("issues-filters", Lucide::ListFilter, t_jsx("Filters"), cx)
                .when(filters > 0, |d| d.child(super::count_pill(filters, cx))),
            cx,
        );
        let views_button = self.menu_trigger(
            "views",
            views::trigger("issues-views", view.as_deref(), modified, cx)
                .tooltip(tip(view.clone().unwrap_or_else(|| Kind::Issue.label()))),
            cx,
        );
        let tracker = (hosts.len() > 1).then(|| {
            let current = hosts
                .iter()
                .find(|o| o.0 == self.prefs.host.clone().unwrap_or_default())
                .cloned()
                .unwrap_or_else(|| hosts[0].clone());
            let icon = tracker_icon(&current.3, 14.);
            self.menu_trigger(
                "tracker",
                crate::ui::dialog::button("issues-tracker", None, "", crate::ui::dialog::Variant::Outline, cx)
                    .child(icon)
                    .child(div().max_w(px(200.)).truncate().child(current.1.clone())),
                cx,
            )
        });
        let refresh = super::refresh_button("issues-refresh", self.pending, t("Refresh issues"), cx)
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.pending {
                    this.fetch(true, cx)
                }
            }));
        // `@lg/issue-list`: below it the search takes its own row and the buttons wrap under it.
        let narrow = self.menus.anchors.narrower("issues-toolbar", super::LIST_LG);
        h_flex()
            .relative()
            .w_full()
            .flex_wrap()
            .gap_2()
            .pb_4()
            .child(self.menus.anchors.width_recorder("issues-toolbar", super::LIST_LG))
            .child(
                div()
                    .min_w_0()
                    .map(|d| if narrow { d.w_full() } else { d.flex_1().min_w(px(192.)) })
                    .child(super::search_field(&self.search, busy, cx)),
            )
            .child(sort)
            .child(filters_button)
            .child(views_button)
            .children(tracker)
            .child(refresh)
    }

    fn render_line(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(index).copied() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let inner = match line {
            Line::Toolbar => self.render_toolbar(cx).into_any_element(),
            Line::Warning => {
                let error = self.error.clone().unwrap_or_default();
                let view = cx.entity().downgrade();
                div()
                    .pb_6()
                    .child(super::kept_rows_warning(
                        t_text("{1} Showing the issues that loaded.", &[&error], None),
                        Rc::new(move |_, cx| {
                            let _ = view.update(cx, |this, cx| this.fetch(false, cx));
                        }),
                        cx,
                    ))
                    .into_any_element()
            }
            Line::Header(group) => self.render_group_header(group, cx),
            Line::Note(group) => {
                let Some(group) = self.groups.get(group) else {
                    return div().into_any_element();
                };
                let text = if !group.tracker.configured {
                    group
                        .tracker
                        .detail
                        .as_deref()
                        .map_or_else(|| t("This tracker cannot be read right now."), model::tracker_detail_text)
                } else if !self.query.is_empty() {
                    t_jsx("Nothing matches that.")
                } else {
                    t_jsx("No issues under these filters.")
                };
                div()
                    .px_3()
                    .pb_1()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(text)
                    .into_any_element()
            }
            Line::Error(group, error) => {
                let Some(error) = self.groups.get(group).and_then(|g| g.errors.get(error)) else {
                    return div().into_any_element();
                };
                div()
                    .px_3()
                    .pb_1()
                    .tw_xs()
                    .text_color(tone(Tone::Destructive, cx))
                    .child(format!("{}: {}", error.project_title, error.message))
                    .into_any_element()
            }
            Line::Row(group, row) => self.render_row(group, row, window, cx),
            Line::More(group) => {
                let Some(host) = self.groups.get(group).map(|g| g.tracker.host.clone()) else {
                    return div().into_any_element();
                };
                let failure = self.page.as_ref().and_then(|p| p.more_failure.clone());
                let label = if self.loading_more {
                    t_jsx("Loading…")
                } else if failure.is_some() {
                    t_jsx("Retry")
                } else {
                    t_jsx("Load more")
                };
                v_flex()
                    .items_start()
                    .gap_1()
                    .when_some(failure, |d, failure| {
                        d.child(
                            div()
                                .px_3()
                                .tw_xs()
                                .text_color(tone(Tone::Destructive, cx))
                                .child(failure),
                        )
                    })
                    .child(
                        crate::ui::dialog::button(
                            SharedString::from(format!("issues-more-{group}")),
                            None,
                            label,
                            crate::ui::dialog::Variant::GhostMuted,
                            cx,
                        )
                        .h(px(28.))
                        .px(px(9.))
                        .when(self.loading_more, |d| d.opacity(0.64))
                        .on_click(cx.listener(move |this, _, _, cx| this.load_more(host.clone(), cx))),
                    )
                    .into_any_element()
            }
        };
        let gap_before = matches!(line, Line::Header(g) if g > 0);
        let top = if line == Line::Toolbar || gap_before { 24. } else { 0. };
        let bottom = if index + 1 == self.lines.len() { 48. } else { 0. };
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(PAGE_GUTTER))
            .child(
                div()
                    .w_full()
                    .max_w(px(PAGE_MAX - 48.))
                    .pt(px(top))
                    .pb(px(bottom))
                    .child(inner),
            )
            .into_any_element()
    }

    fn render_group_header(&self, index: usize, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(group) = self.groups.get(index) else {
            return div().into_any_element();
        };
        let name = model::tracker_name(&group.tracker.tracker);
        let mut rest = String::new();
        if name.to_lowercase() != group.tracker.host {
            rest.push_str(&format!("· {} ", group.tracker.host));
        }
        rest.push_str("· ");
        rest.push_str(&t_with(
            "{count, plural, one {{count} project} other {{count} projects}}",
            &[("count", &crate::i18n::number(group.tracker.project_count))],
        ));
        h_flex()
            .min_w_0()
            .gap(px(6.))
            .px_3()
            .pb_1()
            .whitespace_nowrap()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(tracker_icon(&group.tracker.tracker, 14.))
            .child(div().flex_none().child(name.to_owned()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::NORMAL)
                    .child(rest),
            )
            .into_any_element()
    }

    fn render_row(&self, group: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(g) = self.groups.get(group) else {
            return div().into_any_element();
        };
        let Some(entry) = g.rows.get(row) else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let show_scope = {
            let mut scopes: Vec<String> = g.rows.iter().map(|r| r.scope.to_lowercase()).collect();
            scopes.sort();
            scopes.dedup();
            scopes.len() > 1
        };
        let show_tracker = self.groups.len() > 1;
        let (icon, color) = if entry.state.category == "open" {
            (Lucide::CircleDot, tone(Tone::Open, cx))
        } else if entry
            .state
            .close_reason
            .as_deref()
            .is_some_and(|r| r != "completed")
        {
            (Lucide::CircleSlash, tone(Tone::Draft, cx))
        } else {
            (Lucide::CircleCheck, tone(Tone::Merged, cx))
        };
        let mut status: Vec<AnyElement> = Vec::new();
        if !entry.assignees.is_empty() {
            status.push(
                h_flex()
                    .children(entry.assignees.iter().take(3).enumerate().map(|(i, a)| {
                        div()
                            .rounded_full()
                            .when(i > 0, |d| d.ml(px(-4.)))
                            .border_1()
                            .border_color(theme.background)
                            .child(crate::ui::avatar::avatar(&a.login, a.avatar_url.as_deref(), 16., window, cx))
                    }))
                    .into_any_element(),
            );
        }
        if entry.comment_count > 0 {
            status.push(
                h_flex()
                    .gap(px(2.))
                    .text_color(theme.muted_foreground)
                    .child(lucide(Lucide::MessageSquare).size(px(12.)))
                    .child(entry.comment_count.to_string())
                    .into_any_element(),
            );
        }
        let login = entry.author.as_ref().map_or("ghost", |a| a.login.as_str());
        let mut meta: Vec<AnyElement> = vec![
            h_flex()
                .min_w_0()
                .gap_1()
                .child(crate::ui::avatar::avatar(
                    login,
                    entry.author.as_ref().and_then(|a| a.avatar_url.as_deref()),
                    14.,
                    window,
                    cx,
                ))
                .child(div().min_w_0().truncate().child(login.to_owned()))
                .into_any_element(),
        ];
        if show_tracker {
            meta.push(tracker_icon(&entry.tracker, 12.));
        }
        if show_scope {
            meta.push(div().min_w_0().truncate().child(entry.scope.clone()).into_any_element());
        }
        let shown_labels = entry.labels.len().min(3);
        for (index, label) in entry.labels.iter().take(shown_labels).enumerate() {
            let more = (index == 2 && entry.labels.len() > 3).then(|| format!("+{}", entry.labels.len() - 3));
            meta.push(
                super::label_chip(&label.name, label_color(label.color.as_deref()), more, cx)
                    .into_any_element(),
            );
        }
        let reference = crate::model::issue_detail::Reference {
            project_id: entry.project_id.clone(),
            tracker: entry.tracker.clone(),
            host: Some(entry.host.to_lowercase()),
            scope: entry.scope.clone(),
            key: entry.key.clone(),
        };
        let panel = crate::ui::right_panel::state(&self.stores, crate::state::ISSUES_PANEL, cx);
        let surface_id = crate::model::right_panel::Surface::Issue {
            project_id: reference.project_id.clone(),
            tracker: reference.tracker.clone(),
            host: reference.host.clone(),
            scope: reference.scope.clone(),
            key: reference.key.clone(),
            url: None,
        }
        .id();
        let selected = panel.is_open && panel.active_surface_id.as_deref() == Some(surface_id.as_str());
        let url = entry.url.clone();
        let stores = self.stores.clone();
        let state_name = entry.state.name.clone();
        super::selected_row_frame(SharedString::from(format!("issue-{}", entry.url)), selected, cx)
            .child(
                div()
                    .id(SharedString::from(format!("issue-state-{}", entry.url)))
                    .flex_none()
                    .tooltip(tip(state_name))
                    .child(lucide(icon).size(px(16.)).text_color(color)),
            )
            .child(super::row_lines(
                super::row_number(entry.display_key.clone(), cx),
                &entry.title,
                Vec::new(),
                status,
                meta,
                &entry.updated_at,
                cx,
            ))
            // `selectIssue`: the issue's detail in the page's panel.
            .on_click(move |_, _, cx| {
                crate::ui::right_panel::update(&stores, crate::state::ISSUES_PANEL, cx, |panel| {
                    panel.open_issue(&reference, Some(&url))
                })
            })
            .into_any_element()
    }

    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.supported(cx) {
            return super::unavailable(
                t("Issues unavailable"),
                t("Update this environment's T3 Code server to browse issues."),
                None,
                Lucide::CircleDot, window, cx);
        }
        if self.every_project_hidden(cx) {
            return super::empty()
                .child(super::empty_media_icon(Lucide::CircleDot, cx))
                .child(super::empty_header(t_jsx("Every project is hidden"), None, window, cx))
                .child(
                    crate::ui::dialog::button(
                        "issues-show-all",
                        None,
                        t_jsx("Show all projects"),
                        crate::ui::dialog::Variant::Outline,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.update_prefs(|p| p.hide_projects = None, cx))),
                )
                .into_any_element();
        }
        if self.page.is_none() && (self.pending || self.error.is_none()) {
            return super::ghost_list(7, None, cx);
        }
        if let (None, Some(error)) = (&self.page, &self.error) {
            let view = cx.entity().downgrade();
            return super::unavailable(
                t("Could not load pull requests"),
                error.clone(),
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
        super::empty()
            .child(super::empty_media_icon(Lucide::CircleDot, cx))
            .child(super::empty_header(
                t_jsx("No trackers to read"),
                Some(t_jsx("Add a project whose remote is on a supported tracker.").into()), window, cx))
            .into_any_element()
    }

    fn close_menus(&mut self, cx: &mut Context<Self>) {
        self.menus.close();
        cx.notify();
    }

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
            .map(|(v, l, i)| ((*v).to_owned(), l(), Some(option_icon(*i).into_any_element()), None))
            .collect()
    }

    fn render_filters_menu(&self, cx: &mut Context<Self>) -> Div {
        let open = self.menus.sub.clone();
        let row = |sub: Sub, icon: Lucide, label: String, value: String, cx: &mut Context<Self>| {
            let id = sub.id();
            sub_trigger(
                SharedString::from(format!("issue-filters-{id}")),
                icon,
                label,
                value,
                open.as_deref() == Some(id),
                cx,
            )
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
        let find = |options: &[super::StaticOption], value: &str| {
            options
                .iter()
                .find(|o| o.0 == value)
                .map(|o| ((o.1)(), o.2))
                .unwrap_or_else(|| (all_label(), Lucide::Layers))
        };
        let (state_label, state_icon) = find(&STATE_OPTIONS, &self.prefs.status);
        let (who_label, who_icon) = find(&INVOLVEMENT_OPTIONS, &self.prefs.who);
        let hidden = self.prefs.hide_projects.as_ref().map_or(0, Vec::len);
        let labels = self.prefs.label.clone().unwrap_or_default();
        let has_projects = !self.projects(cx).is_empty() || hidden > 0;
        let mut panel = menu_panel(160., cx)
            .w(px(240.))
            .child(row(Sub::State, state_icon, t_ctx("State", "issue state filter"), state_label, cx))
            .child(row(Sub::Involvement, who_icon, t("Involvement"), who_label, cx));
        if has_projects {
            panel = panel.child(row(
                Sub::Projects,
                Lucide::FolderGit2,
                t("Projects"),
                if hidden == 0 {
                    t("All projects")
                } else {
                    t_with("{hidden} hidden", &[("hidden", &crate::i18n::number(hidden))])
                },
                cx,
            ));
        }
        panel
            .child(popup::separator(cx))
            .child(row(
                Sub::Labels,
                Lucide::Tag,
                t_jsx("Labels"),
                match labels.len() {
                    0 => t_ctx("Any", "no label filter"),
                    1 => labels[0].clone(),
                    n => t_with(
                        "{count, plural, one {{count} label} other {{count} labels}}",
                        &[("count", &crate::i18n::number(n))],
                    ),
                },
                cx,
            ))
            .child(row(
                Sub::Assignee,
                Lucide::User,
                t_jsx("Assignee"),
                self.prefs.assignee.clone().unwrap_or_else(|| t_ctx("Anyone", "no assignee filter")),
                cx,
            ))
    }

    fn picker_search(&self, state: &Entity<InputState>, cx: &App) -> Div {
        let theme = cx.theme();
        div().px_2().pt(px(6.)).pb_1().child(
            h_flex()
                .pb(px(6.))
                .border_b_1()
                .border_color(theme.border.opacity(0.7))
                .child(
                    lucide(if self.candidates_pending { Lucide::LoaderCircle } else { Lucide::Search })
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

    fn render_filter_sub(&self, sub: Sub, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match sub {
            Sub::State => self
                .radio_panel(
                    "issue-state",
                    Self::static_options(&STATE_OPTIONS),
                    &self.prefs.status,
                    true,
                    Some(t_ctx("State", "issue state filter")),
                    Rc::new(|this, value, cx| this.update_prefs(|p| p.status = value, cx)),
                    cx,
                )
                .into_any_element(),
            Sub::Involvement => self
                .radio_panel(
                    "issue-who",
                    Self::static_options(&INVOLVEMENT_OPTIONS),
                    &self.prefs.who,
                    true,
                    Some(t("Involvement")),
                    Rc::new(|this, value, cx| this.update_prefs(|p| p.who = value, cx)),
                    cx,
                )
                .into_any_element(),
            Sub::Projects => {
                let projects = self.projects(cx);
                let all_shown = self.prefs.hide_projects.as_ref().is_none_or(Vec::is_empty);
                let env = self
                    .stores
                    .config
                    .read(cx)
                    .config
                    .raw
                    .pointer("/environment/environmentId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let mut panel = menu_panel(200., cx).max_h(px(360.)).child(
                    item("issue-projects-all", false, true, cx)
                        .child(check_slot(all_shown, cx))
                        .child(option_icon(Lucide::Layers))
                        .child(t("Show all"))
                        .on_click(cx.listener({
                            let env = env.clone();
                            let ids: Vec<String> = projects.iter().map(|p| p.0.clone()).collect();
                            move |this, _, _, cx| {
                                let shown = this.prefs.hide_projects.as_ref().is_none_or(Vec::is_empty);
                                let hidden = if shown {
                                    Some(ids.iter().map(|id| (env.clone(), id.clone())).collect())
                                } else {
                                    None
                                };
                                this.update_prefs(|p| p.hide_projects = hidden, cx);
                            }
                        })),
                );
                panel = panel.child(popup::separator(cx));
                for (index, (id, title)) in projects.into_iter().enumerate() {
                    let shown = !self.prefs.hidden(&id);
                    let env = env.clone();
                    panel = panel.child(
                        item(SharedString::from(format!("issue-project-{index}")), false, true, cx)
                            .child(check_slot(shown, cx))
                            .child(crate::ui::widgets::project_badge(&title, 14., cx).flex_none())
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut hidden = this.prefs.hide_projects.clone().unwrap_or_default();
                                if hidden.iter().any(|(_, p)| *p == id) {
                                    hidden.retain(|(_, p)| *p != id);
                                } else {
                                    hidden.push((env.clone(), id.clone()));
                                }
                                this.update_prefs(|p| p.hide_projects = Some(hidden), cx);
                            })),
                    );
                }
                panel.into_any_element()
            }
            Sub::Labels => {
                let query = self.label_search.read(cx).value().trim().to_lowercase();
                let selected = self.prefs.label.clone().unwrap_or_default();
                let known = self.candidates.as_ref().map(|c| c.0.clone()).unwrap_or_default();
                let mut choices: Vec<(String, Option<String>, Option<String>)> = selected
                    .iter()
                    .filter(|name| !known.iter().any(|k| k.0 == **name))
                    .map(|name| (name.clone(), None, None))
                    .collect();
                choices.extend(known);
                choices.retain(|(name, _, description)| {
                    query.is_empty()
                        || name.to_lowercase().contains(&query)
                        || description.as_deref().is_some_and(|d| d.to_lowercase().contains(&query))
                });
                choices.truncate(30);
                let mut panel = menu_panel(200., cx)
                    .max_h(px(360.))
                    .child(self.picker_search(&self.label_search, cx));
                if choices.is_empty() && !self.candidates_pending {
                    panel = panel.child(item("issue-labels-none", false, false, cx).child(t_jsx("No labels found")));
                }
                for (index, (name, color, _)) in choices.into_iter().enumerate() {
                    let checked = selected.contains(&name);
                    let dot = label_color(color.as_deref())
                        .map(|hex| Hsla::from(rgb(hex)))
                        .unwrap_or(theme.muted_foreground);
                    panel = panel.child(
                        item(SharedString::from(format!("issue-label-{index}")), false, true, cx)
                            .child(check_slot(checked, cx))
                            .child(div().size(px(10.)).flex_none().rounded_full().bg(dot))
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut labels = this.prefs.label.clone().unwrap_or_default();
                                if labels.contains(&name) {
                                    labels.retain(|l| *l != name);
                                } else {
                                    labels.push(name.clone());
                                    labels.truncate(20);
                                }
                                this.update_prefs(|p| p.label = Some(labels), cx);
                            })),
                    );
                }
                if self.candidates.as_ref().is_some_and(|c| c.2) {
                    panel = panel.child(
                        item("issue-labels-more", false, false, cx).child(t_jsx("More labels exist than are listed here.")),
                    );
                }
                panel.into_any_element()
            }
            Sub::Assignee => {
                let query = self.people_search.read(cx).value().trim().to_lowercase();
                let value = self.prefs.assignee.clone();
                let known = self.candidates.as_ref().map(|c| c.1.clone()).unwrap_or_default();
                let mut choices: Vec<(String, Option<String>)> = value
                    .iter()
                    .filter(|v| !known.iter().any(|k| k.0 == **v))
                    .map(|v| (v.clone(), None))
                    .collect();
                choices.extend(known);
                choices.retain(|(login, name)| {
                    query.is_empty()
                        || login.to_lowercase().contains(&query)
                        || name.as_deref().is_some_and(|n| n.to_lowercase().contains(&query))
                });
                choices.truncate(30);
                let mut panel = menu_panel(200., cx)
                    .max_h(px(360.))
                    .child(self.picker_search(&self.people_search, cx))
                    .child(
                        item("issue-assignee-anyone", value.is_none(), true, cx)
                            .child(option_icon(Lucide::Layers))
                            .child(t_jsx_ctx("Anyone", "no assignee filter"))
                            .on_click(cx.listener(|this, _, _, cx| this.update_prefs(|p| p.assignee = None, cx))),
                    );
                for (index, (login, name)) in choices.into_iter().enumerate() {
                    let checked = value.as_deref() == Some(login.as_str());
                    panel = panel.child(
                        item(SharedString::from(format!("issue-assignee-{index}")), checked, true, cx)
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(login.clone()))
                                    .when_some(name, |d, name| {
                                        d.child(
                                            div()
                                                .truncate()
                                                .text_color(theme.muted_foreground)
                                                .child(format!(" · {name}")),
                                        )
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let login = login.clone();
                                this.update_prefs(|p| p.assignee = Some(login), cx)
                            })),
                    );
                }
                if self.candidates.as_ref().is_some_and(|c| c.2) {
                    panel = panel.child(
                        item("issue-people-more", false, false, cx).child(t_jsx("More people exist than are listed here.")),
                    );
                }
                panel.into_any_element()
            }
        }
    }

    fn render_views_menu(&mut self, cx: &mut Context<Self>) -> Div {
        let (selected, modified) = match self.views.current(&self.prefs, |a, b| a.same_view(b)) {
            Some((view, modified)) => (Some(view.id), modified),
            None => (None, false),
        };
        let view = cx.entity().downgrade();
        let w = view.clone();
        let apply = Rc::new(move |index: usize, _: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |this, cx| {
                let Some(saved) = this.views.list.get(index).cloned() else { return };
                this.views.selected = Some(saved.id.clone());
                this.menus.close();
                let next = saved.preferences.normalized();
                this.update_prefs(|p| *p = next, cx);
            });
        });
        let w = view.clone();
        let save = Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |this, cx| {
                this.menus.close();
                let name = if this.prefs.who == "assigned" {
                    t("Issues Assigned to Me")
                } else {
                    String::new()
                };
                this.views.open_editor(None, name, window, cx);
                cx.notify();
            });
        });
        let w = view.clone();
        let update = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |this, cx| {
                let prefs = this.prefs.clone();
                this.views.update_selected(&prefs);
                this.menus.close();
                cx.notify();
            });
        });
        let w = view.clone();
        let rename = Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |this, cx| {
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
        });
        let w = view.clone();
        let delete = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |this, cx| {
                this.views.delete_selected();
                this.menus.close();
                cx.notify();
            });
        });
        views::menu(
            &self.views.list,
            selected.as_deref(),
            modified,
            MenuActions { apply, save, update, rename, delete },
            cx,
        )
    }

    fn render_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.menus.open.clone()?;
        let target = self.menus.anchors.get(&open)?;
        let (panel, align_end): (AnyElement, bool) = match open.as_ref() {
            "sort" => (
                self.radio_panel(
                    "issue-sort",
                    Self::static_options(&SORT_OPTIONS),
                    self.prefs.order.as_deref().unwrap_or("updated"),
                    false,
                    None,
                    Rc::new(|this, value, cx| {
                        this.update_prefs(|p| p.order = Some(value).filter(|v| v == "created"), cx)
                    }),
                    cx,
                )
                .into_any_element(),
                false,
            ),
            "filters" => (self.render_filters_menu(cx).into_any_element(), true),
            "views" => (self.render_views_menu(cx).into_any_element(), false),
            "tracker" => {
                let options = self
                    .host_options()
                    .into_iter()
                    .map(|(value, label, unavailable, kind)| {
                        let icon = if value.is_empty() {
                            option_icon(Lucide::Plug2).into_any_element()
                        } else {
                            tracker_icon(&kind, 14.)
                        };
                        (value, label, Some(icon), unavailable)
                    })
                    .collect();
                let current = self.prefs.host.clone().unwrap_or_default();
                (
                    self.radio_panel(
                        "issue-tracker",
                        options,
                        &current,
                        false,
                        None,
                        Rc::new(|this, value, cx| {
                            this.update_prefs(|p| p.host = Some(value).filter(|v| !v.is_empty()), cx)
                        }),
                        cx,
                    )
                    .into_any_element(),
                    false,
                )
            }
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
                let which = [Sub::State, Sub::Involvement, Sub::Projects, Sub::Labels, Sub::Assignee]
                    .into_iter()
                    .find(|s| s.id() == sub.as_ref())?;
                let row = self.menus.anchors.get(&format!("sub-{}", which.id()))?;
                Some(submenu_layer(row, self.render_filter_sub(which, cx)).into_any_element())
            });
        Some(div().child(layer).children(sub).into_any_element())
    }
}

/// `issueTrackerPresentation(...).Icon`.
fn tracker_icon(tracker: &str, size: f32) -> AnyElement {
    match tracker {
        "github" | "gitlab" => super::pull_requests::source_control_icon(tracker, size),
        "" => lucide(Lucide::Plug2).size(px(size)).flex_none().into_any_element(),
        _ => lucide(Lucide::Ticket).size(px(size)).flex_none().into_any_element(),
    }
}

impl Render for IssuesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let has_rows = self.lines.len() > 1;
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
            let toolbar = self.render_toolbar(cx).into_any_element();
            let body = self.render_body(window, cx);
            div()
                .id("issues-page-scroll")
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
        super::sync_placeholder(&self.search, t("Search issues"), window, cx);
        super::sync_placeholder(&self.label_search, t("Search labels"), window, cx);
        super::sync_placeholder(&self.people_search, t("Search people"), window, cx);
        let menus = self.render_menus(window, cx);
        let dialog = self.views.editor.as_ref().map(|editor| {
            let view = cx.entity().downgrade();
            let w = view.clone();
            let cancel = Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = w.update(cx, |this, cx| {
                    this.views.editor = None;
                    cx.notify();
                });
            }) as crate::ui::dialog::Handler;
            let save = Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    let prefs = this.prefs.clone();
                    this.views.save(&prefs, cx);
                    cx.notify();
                });
            }) as crate::ui::dialog::Handler;
            views::dialog(Kind::Issue, editor, self.views.name_error(cx), cancel, save, cx)
        });
        v_flex()
            .id("issues-page")
            .key_context("IssuesPage")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(theme.background)
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                if this.escape(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.escape(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(super::header(
                "issues-header",
                t_jsx_ctx("Issues", "page title, list of issues"),
                t("Select an issue first"),
                &self.stores,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(body)
                    .when(has_rows, |d| d.child(crate::ui::widgets::scrollbar("issues-scrollbar", &self.list, cx))),
            )
            .children(menus)
            .children(dialog)
    }
}
