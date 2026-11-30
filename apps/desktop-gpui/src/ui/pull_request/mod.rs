//! One pull request's detail panel (`pullRequest/PullRequestDetailPanel.tsx`): the crumbs and
//! header controls (`PullRequestDetailCrumbs`, `PullRequestPrimaryAction`,
//! `PullRequestActionsMenu`), the title block (`PullRequestDetailHeaderBody`), the tab bar
//! (`PullRequestDetailTabBar`, `PullRequestChecksStatusLine`, `PullRequestChecksPopover`), the
//! Summary, Timeline and Code tabs, and the floating comment composer (`PullRequestComposer`).
//! It shows in the pull requests page's panel, in a thread's right panel, and from the details
//! card's pull request row.

mod code;
pub mod parts;
mod picker;
pub mod store;
mod summary;
mod timeline;

use crate::model::change_request::{
    self as model, Detail, Primary, Reference, Term, checks_state, term,
};
use crate::model::diff::DiffLine;
use crate::state::Stores;
use crate::ui::dialog::Variant;
use crate::ui::pages::{Menus, menu_layer, menu_panel};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use store::PullRequests;
pub use summary::project_threads;

/// `useInlineActionConfirm`: an armed action waits this long for its second press.
const CONFIRM: Duration = Duration::from_secs(3);
const COPIED: Duration = Duration::from_millis(1200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Summary,
    Timeline,
    Code,
}

impl Tab {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("timeline") => Tab::Timeline,
            Some("code") => Tab::Code,
            _ => Tab::Summary,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Tab::Summary => "summary",
            Tab::Timeline => "timeline",
            Tab::Code => "code",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tab::Summary => "Summary",
            Tab::Timeline => "Timeline",
            Tab::Code => "Code",
        }
    }
}

/// Where the panel is: the thread it sits beside (handoffs and links go to it), and the right
/// panel tab that holds it.
#[derive(Clone, Debug, Default)]
pub struct Placement {
    pub panel_key: String,
    pub surface_id: String,
    pub thread_id: Option<String>,
}

pub struct PullRequestDetailView {
    stores: Stores,
    store: Entity<PullRequests>,
    pub reference: Reference,
    placement: Placement,
    tab: Tab,
    menus: Menus,
    /// `useInlineActionConfirm`: the action waiting for its confirming press.
    armed: Option<&'static str>,
    _disarm: Option<Task<()>>,
    copied: Option<(&'static str, Instant)>,
    _copied: Option<Task<()>>,
    /// The merge method picked from the menu this session (`uiStateStore.pullRequestMergeMethod`).
    picked_method: Option<String>,
    // Summary.
    summary_scroll: ScrollHandle,
    newest_comments_first: bool,
    shown_conversations: usize,
    show_bots: bool,
    show_resolved: bool,
    closed_sections: HashSet<&'static str>,
    opened_cards: HashSet<String>,
    // Timeline.
    newest_events_first: bool,
    timeline_list: ListState,
    timeline_rows: Rc<Vec<model::Row>>,
    open_groups: HashSet<String>,
    thread_toggles: HashMap<String, bool>,
    // Code.
    code_list: ListState,
    code_lines: Rc<Vec<DiffLine>>,
    expanded: HashSet<String>,
    // Composer.
    composer_open: bool,
    comment: Entity<TextareaState>,
    linked_threads: Vec<(String, String)>,
    picker: Option<picker::Picker>,
    _subscriptions: Vec<Subscription>,
}

impl PullRequestDetailView {
    pub fn new(
        reference: Reference,
        placement: Placement,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = Stores::get(cx);
        let store = store::store(cx);
        let comment = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 12)
                .placeholder("Leave a comment")
        });
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| this.rebuild(cx)),
            cx.observe(&stores.shell, |_, _, cx| cx.notify()),
            cx.subscribe(&comment, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
        ];
        let reference_clone = reference.clone();
        store.update(cx, |store, cx| store.ensure(&reference_clone, cx));
        let mut this = Self {
            stores,
            store,
            reference,
            placement,
            tab,
            menus: Menus::default(),
            armed: None,
            _disarm: None,
            copied: None,
            _copied: None,
            picked_method: None,
            summary_scroll: ScrollHandle::new(),
            newest_comments_first: true,
            shown_conversations: summary::COMMENT_PAGE,
            show_bots: false,
            show_resolved: false,
            closed_sections: HashSet::from(["checks"]),
            opened_cards: HashSet::new(),
            newest_events_first: true,
            timeline_list: ListState::new(0, ListAlignment::Top, px(800.)),
            timeline_rows: Rc::default(),
            open_groups: HashSet::new(),
            thread_toggles: HashMap::new(),
            code_list: ListState::new(0, ListAlignment::Top, px(800.)),
            code_lines: Rc::default(),
            expanded: HashSet::new(),
            composer_open: false,
            comment,
            linked_threads: Vec::new(),
            picker: None,
            _subscriptions: subscriptions,
        };
        if tab == Tab::Code {
            this.enter_code(cx);
        }
        this.rebuild(cx);
        this
    }

    /// Shown again: reads again when the last read is old (`useLiveRefresh`).
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        let reference = self.reference.clone();
        self.store.update(cx, |store, cx| store.ensure(&reference, cx));
    }

    fn slot<'a>(&self, cx: &'a App) -> Option<&'a store::Slot> {
        self.store.read(cx).slot(&self.reference)
    }

    fn detail(&self, cx: &App) -> Option<Rc<Detail>> {
        self.slot(cx).and_then(|s| s.detail.clone())
    }

    fn term(&self, cx: &App) -> Term {
        term(&self.detail(cx).map_or_else(|| "github".to_owned(), |d| d.provider.clone()))
    }

    /// `pullRequestPanelContext`: whether the panel's thread links this pull request.
    fn in_thread(&self, cx: &App) -> bool {
        let shell = &self.stores.shell.read(cx).shell;
        self.placement
            .thread_id
            .as_deref()
            .and_then(|id| shell.thread(id))
            .is_some_and(|thread| model::in_thread(thread, &self.reference))
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let slot = self.store.read(cx).slot(&self.reference);
        let rows = match slot.and_then(|s| s.detail.clone().zip(s.activity.clone())) {
            Some((detail, activity)) => {
                let mut events = model::timeline(&detail, &activity);
                if !self.newest_events_first {
                    events.reverse();
                }
                model::group_timeline(events)
            }
            None => Vec::new(),
        };
        if *self.timeline_rows != rows {
            self.timeline_rows = Rc::new(rows);
            self.timeline_list.reset(self.timeline_rows.len() + 2);
        }
        let lines = slot
            .and_then(|s| s.diff.clone())
            .map(|diff| diff.lines(&self.expanded))
            .unwrap_or_default();
        let lines = if code::split(&self.stores, cx) {
            crate::model::diff::pair_lines(&lines)
        } else {
            lines
        };
        if *self.code_lines != lines {
            self.code_lines = Rc::new(lines);
            self.code_list.reset(self.code_lines.len());
        }
        cx.notify();
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.menus.close();
        if tab == Tab::Code {
            self.enter_code(cx);
        }
        let (stores, key, id) = (
            self.stores.clone(),
            self.placement.panel_key.clone(),
            self.placement.surface_id.clone(),
        );
        if !key.is_empty() {
            crate::ui::right_panel::update(&stores, &key, cx, |panel| {
                panel.set_detail_tab(&id, tab.key())
            });
        }
        cx.notify();
    }

    fn enter_code(&mut self, cx: &mut Context<Self>) {
        let reference = self.reference.clone();
        self.store
            .update(cx, |store, cx| store.ensure_diff(&reference, cx));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let reference = self.reference.clone();
        self.store
            .update(cx, |store, cx| store.refresh_from_host(&reference, cx));
    }

    /// `inlineConfirm.props`: the first press arms, the second within three seconds runs.
    fn confirm(&mut self, key: &'static str, run: impl FnOnce(&mut Self, &mut Context<Self>), cx: &mut Context<Self>) {
        if self.armed == Some(key) {
            self.armed = None;
            self._disarm = None;
            run(self, cx);
        } else {
            self.armed = Some(key);
            self._disarm = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CONFIRM).await;
                let _ = this.update(cx, |this, cx| {
                    this.armed = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn perform(&mut self, action: &str, method: Option<String>, cx: &mut Context<Self>) {
        let reference = self.reference.clone();
        let action = action.to_owned();
        self.menus.close();
        self.store.update(cx, |store, cx| {
            store.run_action(&reference, &action, method, None, cx)
        });
    }

    /// `resolvePullRequestMergeMethod`: this session's pick, the project's default, the
    /// server's, then the host's first.
    fn merge_method(&self, detail: &Detail, cx: &App) -> String {
        let settings = &self.stores.config.read(cx).config.settings;
        let project_default = settings
            .pointer(&format!("/projectSettings/{}/pullRequestMergeMethod", detail.project_id))
            .and_then(Value::as_str);
        let server = settings.get("pullRequestMergeMethod").and_then(Value::as_str);
        model::resolve_merge_method(
            &detail.allowed_merge_methods(),
            &[self.picked_method.as_deref(), project_default, server],
        )
    }

    fn copy(&mut self, which: &'static str, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some((which, Instant::now()));
        self._copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn is_copied(&self, which: &str) -> bool {
        self.copied.is_some_and(|(w, _)| w == which)
    }

    /// `thread.pull-request.link` / `.unlink` for the panel's thread, or the picked one.
    fn set_linked(&mut self, thread_id: &str, link: bool, detail: &Detail, cx: &mut Context<Self>) {
        let parsed = model::parse_change_request_url(&detail.url);
        let host = self
            .reference
            .host
            .clone()
            .or_else(|| parsed.as_ref().map(|p| p.host.clone()))
            .unwrap_or_default();
        let mut command = json!({
            "type": if link { "thread.pull-request.link" } else { "thread.pull-request.unlink" },
            "commandId": crate::client::new_id(),
            "threadId": thread_id,
            "host": host,
            "repository": parsed.as_ref().map_or(self.reference.repository.clone(), |p| p.repository.clone()),
            "number": self.reference.number,
        });
        if link {
            command["url"] = json!(detail.url);
            command["source"] = json!("manual");
        }
        self.stores.dispatch(command);
        self.menus.close();
        cx.notify();
    }

    fn post_comment(&mut self, close: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.comment.read(cx).value().to_string();
        if body.trim().is_empty() {
            return;
        }
        let reference = self.reference.clone();
        let view = cx.entity().downgrade();
        let comment = self.comment.clone();
        let window_handle = window.window_handle();
        self.store.update(cx, |store, cx| {
            store.comment(
                &reference,
                body,
                move |ok, cx| {
                    if !ok {
                        return;
                    }
                    let _ = window_handle.update(cx, |_, window, cx| {
                        comment.update(cx, |state, cx| state.set_value("", window, cx));
                    });
                    let _ = view.update(cx, |this, cx| {
                        this.composer_open = false;
                        if let Some(action) = close {
                            this.perform(action, None, cx);
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
    }

    // Rendering.

    fn render_crumbs(&self, detail: &Detail, condensed: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let state = model::state_key(&detail.state, detail.is_draft);
        let (_, tone) = parts::state_glyph(state, cx);
        let repository_url = model::parse_change_request_url(&detail.url).map(|l| l.repository_url);
        let url = detail.url.clone();
        let open_label = model::open_on_host_label(&detail.provider);
        let number = h_flex()
            .id("pr-detail-number")
            .flex_none()
            .gap(px(2.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(tone)
            .cursor_pointer()
            .tooltip(tip(open_label))
            .child(format!("#{}", detail.number))
            .child(lucide(Lucide::ExternalLink).size(px(10.)))
            .on_click(move |_, _, cx| cx.open_url(&url));
        let row = h_flex()
            .min_w_0()
            .gap_1()
            .tw_xs()
            .text_color(theme.muted_foreground);
        let row = if condensed {
            row.child(number).child(
                div()
                    .id("pr-detail-condensed-title")
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .tooltip(tip(detail.title.clone()))
                    .child(detail.title.clone()),
            )
        } else {
            let repository = detail.repository.clone();
            let foreground = theme.foreground;
            row.child(
                div()
                    .id("pr-detail-repository")
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .when_some(repository_url, |d, url| {
                        d.cursor_pointer()
                            .hover(move |s| s.text_color(foreground))
                            .tooltip(tip(format!("Open {repository} repository")))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    })
                    .child(detail.repository.clone()),
            )
            .child(number)
        };
        div()
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .pl_4()
            .flex()
            .items_center()
            .overflow_hidden()
            .child(row)
            .into_any_element()
    }

    fn render_primary(&self, detail: &Detail, checks: Option<&str>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let pending = self.slot(cx).and_then(|s| s.action.clone());
        let busy = pending.is_some();
        let method = self.merge_method(detail, cx);
        let armed_label = detail
            .auto_merge_method
            .as_deref()
            .map_or("Auto-merge", model::auto_merge_label);
        let primary = model::primary_control(detail, checks);
        let auto_armed = detail.state == "open" && detail.auto_merge_enabled == Some(true);
        let info = crate::theme::extra(cx).info_foreground;
        let info_badge = || {
            h_flex()
                .id("pr-auto-merge-armed")
                .flex_none()
                .h(px(24.))
                .px(px(7.))
                .gap_1()
                .rounded(px(8.))
                .bg(info.opacity(if theme.is_dark() { 0.16 } else { 0.08 }))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(info)
                .tooltip(tip(format!(
                    "{armed_label}: the host will merge this on its own once its requirements are met"
                )))
                .child(lucide(Lucide::GitMerge).size(px(14.)))
                .child(armed_label)
                .into_any_element()
        };
        let mut out = Vec::new();
        if auto_armed && primary != Some(Primary::AutoMergeArmed) {
            out.push(info_badge());
        }
        match primary {
            Some(Primary::Resolve) => out.push(
                parts::xs_button(
                    "pr-resolve-conflicts",
                    Some(Lucide::TriangleAlert),
                    "Resolve conflicts",
                    Variant::DestructiveOutline,
                    false,
                    cx,
                )
                .tooltip(tip("Resolve conflicts"))
                .into_any_element(),
            ),
            Some(Primary::Ready) => out.push(
                parts::xs_button(
                    "pr-ready",
                    Some(Lucide::GitPullRequestArrow),
                    "Ready for review",
                    Variant::Primary,
                    !busy,
                    cx,
                )
                .tooltip(tip("Ready for review"))
                .when(!busy, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.perform("ready", None, cx)))
                })
                .into_any_element(),
            ),
            Some(primary @ (Primary::Merge | Primary::EnableAutoMerge)) => {
                let (key, idle, pending_label, confirm) = if primary == Primary::Merge {
                    ("merge", model::merge_method_label(&method), "Merging...", "Confirm merge?")
                } else {
                    ("enable-auto-merge", model::auto_merge_label(&method), "Enabling...", "Confirm auto-merge?")
                };
                let armed = self.armed == Some(key);
                let label = if pending.as_deref() == Some(key) {
                    pending_label
                } else if armed {
                    confirm
                } else {
                    idle
                };
                let method = method.clone();
                out.push(
                    parts::xs_button(
                        SharedString::from(format!("pr-primary-{key}")),
                        Some(if armed { Lucide::Check } else { Lucide::GitMerge }),
                        label,
                        Variant::Primary,
                        !busy,
                        cx,
                    )
                    .tooltip(tip(label))
                    .when(!busy, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            let method = method.clone();
                            this.confirm(key, move |this, cx| this.perform(key, Some(method), cx), cx)
                        }))
                    })
                    .into_any_element(),
                );
            }
            Some(Primary::AutoMergeArmed) => out.push(info_badge()),
            Some(state @ (Primary::Merged | Primary::Closed)) => {
                let key = if state == Primary::Merged { "merged" } else { "closed" };
                let (icon, tone) = parts::state_glyph(key, cx);
                out.push(
                    parts::control_badge(cx)
                        .child(
                            h_flex()
                                .gap_1()
                                .text_color(tone)
                                .child(icon.size(px(14.)))
                                .child(model::state_label(key)),
                        )
                        .into_any_element(),
                );
            }
            None => {}
        }
        out
    }

    fn render_menu_trigger(&self, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let refreshing = self.slot(cx).is_some_and(|s| s.refreshing);
        let term = term(&detail.provider);
        let open = self.menus.is_open("pr-actions");
        let accent = cx.theme().accent;
        parts::icon_xs(
            "pr-actions-trigger",
            if refreshing { Lucide::LoaderCircle } else { Lucide::Ellipsis },
            Variant::GhostMuted,
            cx,
        )
        .relative()
        .when(open, |b| b.bg(accent))
        .tooltip(tip(if refreshing {
            format!("Refreshing {}", term.singular)
        } else {
            format!("More {} actions", term.singular)
        }))
        .child(self.menus.anchors.recorder("pr-actions"))
        .on_click(cx.listener(|this, _, _, cx| {
            this.menus.toggle("pr-actions");
            cx.notify();
        }))
        .into_any_element()
    }

    /// `PullRequestActionsMenu`.
    fn render_actions_menu(&self, detail: &Detail, checks: Option<&str>, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let term = term(&detail.provider);
        let slot = self.slot(cx);
        let pending = slot.and_then(|s| s.action.clone());
        let busy = pending.is_some();
        let refreshing = slot.is_some_and(|s| s.refreshing);
        let primary = model::primary_control(detail, checks);
        let allowed = detail.allowed_merge_methods();
        let method = self.merge_method(detail, cx);
        let conflicting = detail.conflicting();
        let auto_armed = detail.state == "open" && detail.auto_merge_enabled == Some(true);
        let shows_draft_toggle = detail.state == "open"
            && detail.can(if detail.is_draft { "ready" } else { "draft" })
            && !(detail.is_draft && primary == Some(Primary::Ready));
        let shows_auto_merge = detail.state == "open"
            && ((auto_armed && detail.can("disable-auto-merge"))
                || (!auto_armed
                    && primary != Some(Primary::EnableAutoMerge)
                    && !detail.is_draft
                    && !conflicting
                    && detail.can("enable-auto-merge")
                    && !allowed.is_empty()));
        let shows_merge_now = detail.state == "open"
            && matches!(primary, Some(Primary::EnableAutoMerge | Primary::AutoMergeArmed))
            && detail.can("merge")
            && !detail.is_draft
            && !conflicting
            && !allowed.is_empty();
        let shows_methods = detail.state == "open"
            && detail.can("merge")
            && !detail.is_draft
            && !conflicting
            && allowed.len() > 1;
        let icon = |icon: Lucide| lucide(icon).size(px(14.)).into_any_element();
        let mut panel = menu_panel(224., cx);
        // `PullRequestThreadLinks display="menu-item"`.
        let thread = self.placement.thread_id.clone();
        let linked_here = self.in_thread(cx);
        let link_label = if linked_here {
            "Unlink from this thread"
        } else if thread.is_some() {
            "Link to this thread"
        } else {
            "Link to thread"
        };
        panel = panel.child(
            parts::menu_row(
                "pr-menu-link",
                Some(icon(if linked_here { Lucide::Unlink2 } else { Lucide::Link2 })),
                link_label,
                false,
                true,
                cx,
            )
            .relative()
            .child(self.menus.anchors.recorder("pr-menu-link"))
            .on_click(cx.listener(move |this, _, _, cx| {
                let Some(detail) = this.detail(cx) else { return };
                match this.placement.thread_id.clone() {
                    Some(thread) => this.set_linked(&thread, !linked_here, &detail, cx),
                    None => {
                        this.linked_threads = summary::project_threads(&this.stores, &detail.project_id, cx);
                        this.menus.sub = Some("pr-link-picker".into());
                        cx.notify();
                    }
                }
            })),
        );
        panel = panel.child(
            parts::menu_row(
                "pr-menu-refresh",
                Some(icon(if refreshing { Lucide::LoaderCircle } else { Lucide::RefreshCw })),
                "Refresh",
                false,
                !refreshing,
                cx,
            )
            .when(!refreshing, |row| {
                row.on_click(cx.listener(|this, _, _, cx| {
                    this.menus.close();
                    this.refresh(cx);
                }))
            }),
        );
        panel = panel.child(popup::separator(cx));
        if detail.state == "open" {
            if shows_draft_toggle {
                let action = if detail.is_draft { "ready" } else { "draft" };
                panel = panel.child(
                    parts::menu_row(
                        "pr-menu-draft",
                        Some(icon(if detail.is_draft {
                            Lucide::GitPullRequestArrow
                        } else {
                            Lucide::GitPullRequestDraft
                        })),
                        if detail.is_draft { "Ready for review" } else { "Convert to draft" },
                        false,
                        !busy,
                        cx,
                    )
                    .when(!busy, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| this.perform(action, None, cx)))
                    }),
                );
            }
            if shows_merge_now {
                let armed = self.armed == Some("merge-now");
                let method = method.clone();
                panel = panel.child(
                    parts::menu_row(
                        "pr-menu-merge-now",
                        Some(icon(Lucide::GitMerge)),
                        if armed { "Confirm merge?" } else { "Merge now" },
                        false,
                        !busy,
                        cx,
                    )
                    .when(!busy, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            let method = method.clone();
                            this.confirm("merge-now", move |this, cx| this.perform("merge", Some(method), cx), cx)
                        }))
                    }),
                );
            }
            if auto_armed && detail.can("disable-auto-merge") {
                panel = panel.child(
                    parts::menu_row("pr-menu-auto-off", Some(icon(Lucide::GitMerge)), "Disable auto-merge", false, !busy, cx)
                        .when(!busy, |row| {
                            row.on_click(cx.listener(|this, _, _, cx| this.perform("disable-auto-merge", None, cx)))
                        }),
                );
            } else if shows_auto_merge {
                let armed = self.armed == Some("auto-merge-menu");
                let method = method.clone();
                panel = panel.child(
                    parts::menu_row(
                        "pr-menu-auto-on",
                        Some(icon(Lucide::GitMerge)),
                        if armed { "Confirm auto-merge?" } else { "Enable auto-merge" },
                        false,
                        !busy,
                        cx,
                    )
                    .when(!busy, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            let method = method.clone();
                            this.confirm(
                                "auto-merge-menu",
                                move |this, cx| this.perform("enable-auto-merge", Some(method), cx),
                                cx,
                            )
                        }))
                    }),
                );
            }
            if shows_methods {
                if shows_draft_toggle || shows_merge_now || shows_auto_merge {
                    panel = panel.child(popup::separator(cx));
                }
                for candidate in allowed {
                    let checked = candidate == method;
                    let pick = candidate.clone();
                    panel = panel.child(
                        crate::ui::pages::item(SharedString::from(format!("pr-method-{candidate}")), checked, !busy, cx)
                            .child(crate::ui::pages::check_slot(checked, cx))
                            .child(lucide(Lucide::GitMerge).size(px(14.)).flex_none())
                            .child(model::merge_method_label(&candidate))
                            .when(!busy, |row| {
                                row.on_click(cx.listener(move |this, _, _, cx| {
                                    this.picked_method = Some(pick.clone());
                                    this.menus.close();
                                    cx.notify();
                                }))
                            }),
                    );
                }
            }
            if shows_draft_toggle || shows_auto_merge || shows_merge_now || shows_methods {
                panel = panel.child(popup::separator(cx));
            }
        }
        let url = detail.url.clone();
        panel = panel.child(
            parts::menu_row("pr-menu-open", Some(icon(Lucide::ArrowUpRight)), model::open_on_host_label(&detail.provider), false, true, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menus.close();
                    cx.open_url(&url);
                    cx.notify();
                })),
        );
        let url = detail.url.clone();
        panel = panel.child(
            parts::menu_row("pr-menu-copy-link", Some(icon(Lucide::Link)), "Copy link", false, true, cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.menus.close();
                    this.copy("link", url.clone(), cx);
                }),
            ),
        );
        let number = format!("#{}", detail.number);
        panel = panel.child(
            parts::menu_row("pr-menu-copy-number", Some(icon(Lucide::Copy)), format!("Copy {} number", term.short), false, true, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menus.close();
                    this.copy("number", number.clone(), cx);
                })),
        );
        if detail.state == "open" && detail.can("close") {
            let armed = self.armed == Some("close");
            panel = panel.child(popup::separator(cx)).child(
                parts::menu_row(
                    "pr-menu-close",
                    Some(icon(Lucide::GitPullRequestClosed)),
                    if armed { "Confirm close?".to_owned() } else { format!("Close {}", term.singular) },
                    true,
                    !busy,
                    cx,
                )
                .when(!busy, |row| {
                    row.on_click(cx.listener(|this, _, _, cx| {
                        this.confirm("close", |this, cx| this.perform("close", None, cx), cx)
                    }))
                }),
            );
        } else if detail.state == "closed" && detail.can("reopen") {
            panel = panel.child(popup::separator(cx)).child(
                parts::menu_row("pr-menu-reopen", Some(icon(Lucide::GitPullRequestArrow)), format!("Reopen {}", term.singular), false, !busy, cx)
                    .when(!busy, |row| {
                        row.on_click(cx.listener(|this, _, _, cx| this.perform("reopen", None, cx)))
                    }),
            );
        } else if detail.state == "merged" && detail.can("revert") {
            let armed = self.armed == Some("revert");
            panel = panel.child(popup::separator(cx)).child(
                parts::menu_row("pr-menu-revert", Some(icon(Lucide::RotateCcw)), if armed { "Confirm revert?" } else { "Revert changes" }, armed, !busy, cx)
                    .when(!busy, |row| {
                        row.on_click(cx.listener(|this, _, _, cx| {
                            this.confirm("revert", |this, cx| this.perform("revert", None, cx), cx)
                        }))
                    }),
            );
        }
        if detail.can_delete_branch() {
            let branch = detail.head_branch.clone();
            let repository = detail
                .head_repository_name_with_owner
                .clone()
                .unwrap_or_else(|| detail.repository.clone());
            let label = if pending.as_deref() == Some("delete-branch") { "Deleting branch..." } else { "Delete branch" };
            panel = panel.child(popup::separator(cx)).child(
                crate::ui::pages::item("pr-menu-delete-branch", false, !busy, cx)
                    .items_start()
                    .text_color(theme.danger)
                    .child(
                        svg()
                            .path("icons/trash-2.svg")
                            .size(px(14.))
                            .mt_1()
                            .flex_none()
                            .text_color(theme.danger),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(label)
                            .child(
                                div()
                                    .truncate()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(branch.clone()),
                            ),
                    )
                    .when(!busy, |row| {
                        row.on_click(cx.listener(move |this, _, window, cx| {
                            this.menus.close();
                            let view = cx.entity().downgrade();
                            let description = format!(
                                "This deletes {branch} from {repository}. Local branches and worktrees are not changed."
                            );
                            parts::open_confirm(
                                crate::ui::dialog::Confirm {
                                    title: format!("Delete branch {branch}?").into(),
                                    description: Some(description.into()),
                                    destructive: true,
                                    on_confirm: Rc::new(move |_, cx| {
                                        let _ = view.update(cx, |this, cx| this.perform("delete-branch", None, cx));
                                    }),
                                },
                                window,
                                cx,
                            );
                        }))
                    }),
            );
        }
        panel
    }

    /// The "Link to thread" picker in a page's panel: the project's recent threads.
    fn render_link_picker(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let mut panel = menu_panel(240., cx).max_h(px(320.)).child(popup::label("Link to a thread", cx));
        if self.linked_threads.is_empty() {
            panel = panel.child(
                div()
                    .px_2()
                    .py_1p5()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child("No threads in this project yet."),
            );
        }
        let detail = Rc::new(detail.clone());
        for (id, title) in self.linked_threads.iter().take(12) {
            let (id, detail) = (id.clone(), detail.clone());
            panel = panel.child(
                parts::menu_row(SharedString::from(format!("pr-link-{id}")), Some(lucide(Lucide::MessageSquare).size(px(14.)).into_any_element()), title.clone(), false, true, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_linked(&id, true, &detail, cx))),
            );
        }
        panel
    }

    fn render_header_body(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mono = theme.mono_font_family.clone();
        let link = model::parse_change_request_url(&detail.url);
        let profile = detail
            .author
            .as_ref()
            .zip(link.as_ref())
            .and_then(|(actor, link)| model::author_profile_url(&detail.provider, actor, &link.repository_url));
        let author = parts::actor_label("pr-detail-author", detail.author.as_ref(), profile, false, window, cx);
        let updated = div()
            .flex_none()
            .child(format!("updated {}", crate::ui::pages::ago(&detail.updated_at)));
        let checkout = model::checkout_command(&detail.provider, detail.number).map(|command| {
            let copied = self.is_copied("checkout");
            let accent = theme.accent.opacity(0.45);
            let foreground = theme.foreground;
            let text = command.clone();
            div()
                .id("pr-detail-checkout")
                .ml_auto()
                .min_w_0()
                .flex_shrink(1.)
                .px_1()
                .py(px(2.))
                .rounded(px(4.))
                .font_family(mono.clone())
                .cursor_pointer()
                .hover(move |s| s.bg(accent).text_color(foreground))
                .tooltip(tip(if copied { "Checkout command copied" } else { "Copy checkout command" }))
                .child(div().truncate().child(if copied { "Copied".to_owned() } else { command }))
                .on_click(cx.listener(move |this, _, _, cx| this.copy("checkout", text.clone(), cx)))
        });
        let head_copied = self.is_copied("head");
        let head = detail.head_branch.clone();
        let accent = theme.accent.opacity(0.45);
        let foreground = theme.foreground;
        let files = detail.changed_files;
        v_flex()
            .w_full()
            .min_w_0()
            .mt_1()
            .px_4()
            .pb_4()
            .child(
                h_flex().min_h(px(24.)).min_w_0().child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .tw(16., 22.)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(detail.title.clone()),
                ),
            )
            .child(
                h_flex()
                    .mt_2()
                    .min_h(px(20.))
                    .min_w_0()
                    .gap_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(parts::meta_line(vec![author.into_any_element(), updated.into_any_element()], cx).whitespace_nowrap())
                    .children(checkout),
            )
            .child(
                h_flex()
                    .mt_4()
                    .min_h(px(20.))
                    .min_w_0()
                    .gap_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.))
                            .font_family(mono.clone())
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child(div().flex_none().max_w(px(160.)).truncate().child(detail.base_branch.clone()))
                            .child(
                                lucide(Lucide::ArrowLeft)
                                    .size(px(14.))
                                    .flex_none()
                                    .text_color(theme.muted_foreground.opacity(0.42)),
                            )
                            .child(
                                div()
                                    .id("pr-detail-head")
                                    .min_w_0()
                                    .flex_shrink(1.)
                                    .px_1()
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(accent).text_color(foreground))
                                    .tooltip(tip(if head_copied {
                                        "Branch name copied".to_owned()
                                    } else {
                                        format!("Copy {} branch", self.term(cx).singular)
                                    }))
                                    .child(div().truncate().child(if head_copied { "Copied".to_owned() } else { head.clone() }))
                                    .on_click(cx.listener(move |this, _, _, cx| this.copy("head", head.clone(), cx))),
                            ),
                    )
                    .child(
                        h_flex()
                            .ml_auto()
                            .flex_none()
                            .gap_2()
                            .child(
                                h_flex()
                                    .min_w(px(64.))
                                    .justify_end()
                                    .gap(px(6.))
                                    .child(lucide(Lucide::FileDiff).size(px(14.)))
                                    .child(format!(
                                        "{} {}",
                                        crate::model::usage::format_count(files as f64),
                                        if files == 1 { "file" } else { "files" }
                                    )),
                            )
                            .children(self.render_breakdown_stat(detail, cx)),
                    ),
            )
            .into_any_element()
    }

    /// `PullRequestChangeBreakdownStat`: the diff stat, its tooltip splitting the lines by kind.
    fn render_breakdown_stat(&self, detail: &Detail, cx: &App) -> Option<AnyElement> {
        let stat = parts::diff_stat(detail.additions, detail.deletions, cx)?;
        let rows = self.slot(cx).and_then(|s| s.breakdown).map(|b| b.rows()).unwrap_or_default();
        let tooltip = rows
            .iter()
            .map(|(kind, count)| format!("{kind}: +{} -{}", count.additions, count.deletions))
            .collect::<Vec<_>>()
            .join("\n");
        Some(
            div()
                .id("pr-detail-diffstat")
                .child(stat)
                .when(!tooltip.is_empty(), |d| d.tooltip(tip(tooltip)))
                .into_any_element(),
        )
    }

    /// The condensed header's one line: avatar and time, branches, files and stat.
    fn render_condensed(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let author = parts::actor_label("pr-detail-author-mini", detail.author.as_ref(), None, true, window, cx);
        h_flex()
            .px_4()
            .pb_2()
            .pt_1()
            .min_w_0()
            .gap_2()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .flex_shrink(1.)
                    .min_w_0()
                    .gap(px(6.))
                    .child(author)
                    .child(div().flex_none().child(crate::ui::pages::ago(&detail.updated_at))),
            )
            .child(div().h(px(12.)).w_px().flex_none().bg(theme.border.opacity(0.7)))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .font_family(theme.mono_font_family.clone())
                    .tw_2xs()
                    .text_color(theme.muted_foreground.opacity(0.65))
                    .child(div().flex_none().child(detail.base_branch.clone()))
                    .child(lucide(Lucide::ArrowLeft).size(px(12.)).flex_none().opacity(0.6))
                    .child(div().min_w_0().truncate().child(detail.head_branch.clone())),
            )
            .child(
                h_flex()
                    .ml_auto()
                    .flex_none()
                    .gap_2()
                    .tw_2xs()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(lucide(Lucide::FileDiff).size(px(12.)))
                            .child(crate::model::usage::format_count(detail.changed_files as f64)),
                    )
                    .children(parts::diff_stat(detail.additions, detail.deletions, cx)),
            )
            .into_any_element()
    }

    fn render_tab_bar(&self, detail: &Detail, checks_state: Option<&'static str>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let mut tabs = vec![Tab::Summary, Tab::Timeline];
        if detail.capabilities.diff {
            tabs.push(Tab::Code);
        }
        let pressed = if dark { theme.input.opacity(0.72) } else { theme.background };
        let hover = if dark { theme.input.opacity(0.32) } else { theme.background.opacity(0.55) };
        let group = h_flex()
            .flex_none()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(theme.input.opacity(0.4))
            .children(tabs.into_iter().map(|tab| {
                let on = self.tab == tab;
                let foreground = theme.foreground;
                div()
                    .id(SharedString::from(format!("pr-tab-{}", tab.key())))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .map(|d| {
                        if on {
                            d.bg(pressed).text_color(theme.foreground).shadow(vec![BoxShadow {
                                color: hsla(0., 0., 0., 0.1),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(2.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                        } else {
                            d.text_color(theme.muted_foreground)
                                .hover(move |s| s.bg(hover).text_color(foreground))
                        }
                    })
                    .child(tab.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.select_tab(tab, cx)))
            }));
        let extra: AnyElement = match self.tab {
            Tab::Summary => {
                let approvals = detail.state == "open" && detail.workflow_approvals_required.unwrap_or(0) > 0;
                if approvals && detail.can("approve-workflows") {
                    let busy = self.slot(cx).is_some_and(|s| s.action.is_some());
                    let armed = self.armed == Some("approve-workflows");
                    parts::xs_button(
                        "pr-approve-workflows",
                        Some(Lucide::Play),
                        if armed { "Confirm approve?" } else { "Approve workflows to run" },
                        Variant::Outline,
                        !busy,
                        cx,
                    )
                    .ml_auto()
                    .text_color(crate::theme::extra(cx).warning_foreground)
                    .when(!busy, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.confirm("approve-workflows", |this, cx| this.perform("approve-workflows", None, cx), cx)
                        }))
                    })
                    .into_any_element()
                } else {
                    let checks = self.slot(cx).map(|s| s.checks()).unwrap_or_default();
                    let summary = model::summarize_checks(&checks);
                    let icon = match checks_state {
                        Some(state) => div()
                            .id("pr-checks-trigger")
                            .relative()
                            .flex()
                            .cursor_pointer()
                            .child(parts::checks_state_icon(state, 14., cx))
                            .child(self.menus.anchors.recorder("pr-checks"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.menus.toggle("pr-checks");
                                cx.notify();
                            }))
                            .into_any_element(),
                        None => lucide(Lucide::CircleDot).size(px(14.)).into_any_element(),
                    };
                    h_flex()
                        .ml_auto()
                        .flex_1()
                        .min_w_0()
                        .h(px(16.))
                        .justify_end()
                        .gap(px(6.))
                        .overflow_hidden()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(icon)
                        .child(div().whitespace_nowrap().child(summary))
                        .into_any_element()
                }
            }
            Tab::Timeline => self.render_timeline_meta(cx),
            Tab::Code => div().into_any_element(),
        };
        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap_2()
            .border_t_1()
            .border_color(theme.border.opacity(0.6))
            .px_4()
            .py_2()
            .child(group)
            .child(extra)
            .into_any_element()
    }

    /// `PullRequestChecksPopover`'s panel.
    fn render_checks_popover(&self, state: &str, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let checks = self.slot(cx).map(|s| s.checks()).unwrap_or_default();
        let (attention, running, completed) = model::group_checks(&checks);
        let collapse = !attention.is_empty() || !running.is_empty();
        let show_all = self.menus.sub.as_deref() == Some("all-checks");
        let can_collapse = collapse && !completed.is_empty();
        let visible: Vec<_> = attention
            .into_iter()
            .chain(running)
            .chain(completed.into_iter().filter(|_| show_all || !can_collapse))
            .cloned()
            .collect();
        let mut list = v_flex().gap_1();
        for (index, check) in visible.iter().enumerate() {
            let url = check.url.clone();
            list = list.child(
                h_flex()
                    .gap_2()
                    .tw_xs()
                    .child(parts::check_icon(&check.status, cx))
                    .child(
                        div()
                            .id(("pr-check-name", index))
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .tooltip(tip(check.description.clone().unwrap_or_else(|| check.name.clone())))
                            .child(check.name.clone()),
                    )
                    .child(div().flex_none().whitespace_nowrap().text_color(theme.muted_foreground).child(parts::check_row_label(check)))
                    .when_some(url, |row, url| {
                        let primary = theme.primary;
                        row.child(
                            div()
                                .id(("pr-check-details", index))
                                .flex_none()
                                .text_color(primary)
                                .cursor_pointer()
                                .child("Details")
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    }),
            );
        }
        popup::surface(cx)
            .w(px(320.))
            .p_4()
            .gap_0()
            .child(div().mb_2().tw_sm().font_weight(FontWeight::MEDIUM).child(model::checks_state_label(state)))
            .child(div().mb_2().tw_xs().text_color(theme.muted_foreground).child(model::summarize_checks(&checks)))
            .child(if checks.is_empty() {
                div().tw_xs().text_color(theme.muted_foreground).child("No checks reported").into_any_element()
            } else {
                div()
                    .id("pr-checks-list")
                    .max_h(px(256.))
                    .overflow_y_scroll()
                    .child(list)
                    .into_any_element()
            })
            .when(can_collapse, |d| {
                d.child(
                    parts::xs_button("pr-checks-all", None, if show_all { "Show less" } else { "Show all" }, Variant::Ghost, true, cx)
                        .mt_1()
                        .self_start()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.menus.sub = if show_all { None } else { Some("all-checks".into()) };
                            cx.notify();
                        })),
                )
            })
    }

    /// `PullRequestComposer`: the glass button and, open, the comment form above it.
    fn render_composer(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let can_comment = detail.capabilities.comment && detail.viewer_permissions.comment;
        if !can_comment {
            return None;
        }
        let theme = cx.theme().clone();
        let term = term(&detail.provider);
        let trigger = div()
            .id("pr-composer-trigger")
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .border_1()
            .border_color(popup::glass_border(cx))
            .map(|d| popup::glass_backdrop(d, cx))
            .cursor_pointer()
            .tooltip(tip(format!("Comment on {}", term.singular)))
            .child(lucide(Lucide::MessageSquare).size(px(16.)).text_color(theme.foreground))
            .on_click(cx.listener(|this, _, window, cx| {
                this.composer_open = !this.composer_open;
                if this.composer_open {
                    this.comment.update(cx, |state, cx| state.focus(window, cx));
                }
                cx.notify();
            }));
        let commenting = self.slot(cx).is_some_and(|s| s.commenting);
        let busy = commenting || self.slot(cx).is_some_and(|s| s.action.is_some());
        let empty = self.comment.read(cx).value().trim().is_empty();
        let form = self.composer_open.then(|| {
            let close_action = if detail.state == "open" && detail.can("close") {
                Some(("close", "Close with comment", Lucide::GitPullRequestClosed))
            } else if detail.state == "closed" && detail.can("reopen") {
                Some(("reopen", "Reopen with comment", Lucide::GitPullRequestArrow))
            } else {
                None
            };
            let focus = self.comment.read(cx).focus_handle(cx);
            popup::surface(cx)
                .absolute()
                .bottom(px(40.))
                .right_0()
                .w(px(384.))
                .p_4()
                .occlude()
                .child(
                    h_flex()
                        .mb_3()
                        .justify_between()
                        .gap_2()
                        .child(div().tw_sm().font_weight(FontWeight::SEMIBOLD).child(format!("Comment on {}", term.singular)))
                        .child(
                            parts::icon_xs("pr-composer-close", Lucide::X, Variant::Ghost, cx).on_click(cx.listener(|this, _, _, cx| {
                                this.composer_open = false;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .child(crate::ui::widgets::input_focus_ring(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(theme.input)
                                .bg(crate::ui::dialog::control_fill(cx))
                                .px(px(10.))
                                .py_1()
                                .tw_sm()
                                .child(Textarea::new(&self.comment).appearance(false).xsmall().tw_sm().w_full()),
                            &focus,
                            cx,
                        ))
                        .child(
                            h_flex()
                                .flex_wrap()
                                .justify_end()
                                .gap_2()
                                .children(close_action.map(|(action, label, icon)| {
                                    parts::sm_button("pr-composer-close-action", "", Variant::Outline, !busy && !empty, cx)
                                        .child(lucide(icon).size(px(14.)).text_color(theme.muted_foreground))
                                        .child(label)
                                        .when(!busy && !empty, |b| {
                                            b.on_click(cx.listener(move |this, _, window, cx| this.post_comment(Some(action), window, cx)))
                                        })
                                }))
                                .child(
                                    parts::sm_button(
                                        "pr-composer-send",
                                        if commenting { "Posting..." } else { "Comment" },
                                        Variant::Primary,
                                        !busy && !empty,
                                        cx,
                                    )
                                    .when(!busy && !empty, |b| {
                                        b.on_click(cx.listener(|this, _, window, cx| this.post_comment(None, window, cx)))
                                    }),
                                ),
                        ),
                )
        });
        let _ = window;
        Some(
            div()
                .absolute()
                .right_4()
                .bottom_3()
                .child(trigger)
                .children(form)
                .into_any_element(),
        )
    }

    fn render_menus(&mut self, detail: &Detail, checks: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.menus.open.clone()?;
        let target = self.menus.anchors.get(&open)?;
        let view = cx.entity().downgrade();
        let close = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.close_menus(cx));
        };
        let (panel, align_end) = match open.as_ref() {
            "pr-actions" => (self.render_actions_menu(detail, checks, cx).into_any_element(), true),
            "pr-checks" => (self.render_checks_popover(checks.unwrap_or("pending"), cx).into_any_element(), false),
            "pr-comment-filter" => (self.render_comment_filter(cx).into_any_element(), true),
            "pr-reviewers" | "pr-labels" => (self.render_picker(window, cx).into_any_element(), false),
            _ => return None,
        };
        let sub = (open.as_ref() == "pr-actions" && self.menus.sub.as_deref() == Some("pr-link-picker"))
            .then(|| self.menus.anchors.get("pr-menu-link"))
            .flatten()
            .map(|row| crate::ui::pages::submenu_layer(row, self.render_link_picker(detail, cx)));
        Some(
            div()
                .child(menu_layer(target, align_end, panel, close, window))
                .children(sub)
                .into_any_element(),
        )
    }
}

impl Render for PullRequestDetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let slot = self.slot(cx);
        let detail = slot.and_then(|s| s.detail.clone());
        let Some(detail) = detail else {
            let (error, not_found, pending) = slot.map_or((None, false, true), |s| {
                (s.detail_error.clone(), s.not_found, s.detail_pending)
            });
            return v_flex()
                .id("pr-detail")
                .size_full()
                .bg(theme.background)
                .child(match error {
                    Some(error) if !pending => summary::unavailable(&self.reference, error, not_found, cx.entity().downgrade(), window, cx),
                    _ => summary::ghost(&self.reference, cx),
                })
                .into_any_element();
        };
        let checks = self.slot(cx).map(|s| s.checks()).unwrap_or_default();
        // List rollups can omit workflows awaiting approval; only the detail can clear those.
        let mut state = checks_state(&checks);
        if state != Some("failing") && checks.iter().any(|c| c.status == "action-required") {
            state = Some("pending");
        }
        let condensed = match self.tab {
            Tab::Summary => f32::from(-self.summary_scroll.offset().y) > 140.,
            Tab::Timeline => self.timeline_list.logical_scroll_top().item_ix > 1,
            Tab::Code => self.code_list.logical_scroll_top().item_ix > 4,
        };
        let mut controls = h_flex()
            .mr_4()
            .h(px(28.))
            .flex_none()
            .justify_end()
            .gap_1();
        if detail.visibility.as_deref() == Some("private") {
            controls = controls.child(
                parts::control_badge(cx).child(
                    h_flex()
                        .gap_1()
                        .text_color(theme.muted_foreground)
                        .child(lucide(Lucide::Lock).size(px(14.)))
                        .child("Private"),
                ),
            );
        }
        controls = controls
            .children(self.render_primary(&detail, state, cx))
            .child(self.render_menu_trigger(&detail, cx));
        let header = v_flex()
            .w_full()
            .flex_none()
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .child(self.render_crumbs(&detail, condensed, cx))
                    .child(controls),
            )
            .child(if condensed {
                self.render_condensed(&detail, window, cx)
            } else {
                self.render_header_body(&detail, window, cx)
            })
            .child(self.render_tab_bar(&detail, state, cx));
        let body = match self.tab {
            Tab::Summary => self.render_summary(&detail, window, cx),
            Tab::Timeline => self.render_timeline(&detail, window, cx),
            Tab::Code => self.render_code(cx),
        };
        let composer = self.render_composer(&detail, window, cx);
        let menus = self.render_menus(&detail, state, window, cx);
        v_flex()
            .id("pr-detail")
            .relative()
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(header)
            .child(div().relative().flex_1().min_h_0().overflow_hidden().child(body))
            .children(composer)
            .children(menus)
            .into_any_element()
    }
}

/// `PullRequestSurfaceIcon` / `IssueSurfaceIcon`: the tab wears the state of what it shows —
/// from its read detail, else the thread link's snapshot, else a plain glyph.
pub fn tab_icon(stores: &Stores, key: &str, surface: &crate::model::right_panel::Surface, cx: &App) -> AnyElement {
    use crate::model::right_panel::Surface;
    match surface {
        Surface::PullRequest {
            project_id,
            host,
            repository,
            number,
            ..
        } => {
            let reference = Reference {
                project_id: project_id.clone(),
                host: host.clone(),
                repository: repository.clone(),
                number: *number,
            };
            let from_detail = store::read(cx)
                .and_then(|s| s.slot(&reference))
                .and_then(|s| s.detail.as_ref())
                .map(|d| (d.state.clone(), d.is_draft));
            let from_link = || {
                let shell = &stores.shell.read(cx).shell;
                shell
                    .thread(key)
                    .and_then(|t| t.pull_requests.as_deref())
                    .and_then(|links| model::snapshot_state(links, &reference))
            };
            match from_detail.or_else(from_link) {
                Some((state, draft)) => {
                    let (icon, tone) = parts::state_glyph(model::state_key(&state, draft), cx);
                    icon.size(px(12.)).text_color(tone).into_any_element()
                }
                None => lucide(Lucide::GitPullRequestArrow)
                    .size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element(),
            }
        }
        Surface::Issue { .. } => crate::ui::issue_detail::tab_icon(surface, cx),
        _ => div().into_any_element(),
    }
}
