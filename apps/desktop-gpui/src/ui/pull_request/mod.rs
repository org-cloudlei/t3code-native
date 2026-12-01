//! One pull request's detail panel (`pullRequest/PullRequestDetailPanel.tsx`): the crumbs and
//! header controls (`PullRequestDetailCrumbs`, `PullRequestPrimaryAction`,
//! `PullRequestActionsMenu`, the stack and checkout menus), the title block
//! (`PullRequestDetailHeaderBody`, editable), the tab bar (`PullRequestDetailTabBar`,
//! `PullRequestChecksStatusLine`, `PullRequestChecksPopover`), the Summary, Guide, Timeline and
//! Code tabs, and the floating composer (`PullRequestComposer`). It shows in the pull requests
//! page's panel, in a thread's right panel, and from the details card's pull request row.

mod acting;
mod code;
pub mod editing;
pub mod link_preview;
pub mod mini_list;
mod guide;
mod handoff;
mod header;
pub mod parts;
mod picker;
mod review;
pub mod store;
mod summary;
pub mod textarea;
mod timeline;

use crate::model::change_request::{
    self as model, Detail, Primary, Reference, Term, checks_state, term,
};
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::state::{Stores, Toast};
use crate::i18n::t_jsx;
use crate::ui::dialog::Variant;
use crate::ui::pages::{Menus, menu_layer, menu_panel};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use editing::{EditorEvent, MarkdownEditor, ReactionState, TitleEditor};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use store::PullRequests;
pub use summary::project_threads;
use textarea::{CompletingTextarea, Frame};

/// `useInlineActionConfirm`: an armed action waits this long for its second press.
const CONFIRM: Duration = Duration::from_secs(3);
const COPIED: Duration = Duration::from_millis(1200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Summary,
    Guide,
    Timeline,
    Code,
}

impl Tab {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("guide") => Tab::Guide,
            Some("timeline") => Tab::Timeline,
            Some("code") => Tab::Code,
            _ => Tab::Summary,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Tab::Summary => "summary",
            Tab::Guide => "guide",
            Tab::Timeline => "timeline",
            Tab::Code => "code",
        }
    }

    fn label(self) -> String {
        let label = match self {
            Tab::Summary => "Summary",
            Tab::Guide => "Guide",
            Tab::Timeline => "Timeline",
            Tab::Code => "Code",
        };
        t_ctx(label, "pull request tab")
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
    /// The header row's width as last laid out (`@container/pr-header`).
    header_width: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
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
    code_rows: Rc<Vec<crate::model::pr_review::CodeRow>>,
    code_items: Rc<Vec<code::CodeItem>>,
    expanded: HashSet<String>,
    /// The Code tab's scope: one commit, or the whole change.
    commit_scope: Option<String>,
    commit_menu_shown: usize,
    draft: Option<code::Draft>,
    /// The lines pressed or dragged over in the gutter, and the file they are in.
    line_selection: crate::model::line_comments::LineSelection<crate::model::pr_review::RowPoint>,
    selection_path: Option<String>,
    /// Resolved conversations on a line the reader opened (`InlineReviewThreads`).
    shown_threads: HashSet<String>,
    code_thread_open: HashMap<String, bool>,
    replying: Option<(String, Entity<CompletingTextarea>, Subscription)>,
    reply_pending: bool,
    thread_pages: HashMap<String, (Vec<crate::model::change_request::ThreadComment>, Option<String>)>,
    loading_more: HashSet<String>,
    viewed_anchor: Option<String>,
    // Writing in place.
    title_editor: Option<(Entity<TitleEditor>, Subscription)>,
    /// The title the host is taking, shown meanwhile; and one it refused, to edit again.
    title_saving: Option<String>,
    title_failed: Option<String>,
    description_editor: Option<(Entity<MarkdownEditor>, Subscription)>,
    description_saving: Option<String>,
    /// Task boxes ticked in the description, saved one body at a time.
    description_draft: Option<crate::model::pr_review::DescriptionDraft>,
    comment_editor: Option<(String, Entity<MarkdownEditor>, Subscription)>,
    reactions: ReactionState,
    resolving: HashSet<String>,
    // Header.
    seen_head: Option<(String, Option<String>)>,
    default_branch: Option<(String, Option<String>)>,
    _freshness_close: Option<Task<()>>,
    stack_pending: bool,
    /// The hand-off in flight (`handoff`), by kind.
    handoff: Option<String>,
    /// `actingScope`: the environment picked to act on a pull request, by its URL.
    acting_env: Option<(String, crate::environment::EnvId)>,
    // Guide.
    guide_scroll: ScrollHandle,
    guide_focus: FocusHandle,
    guide_width: Rc<Cell<Pixels>>,
    guide_rail_open: bool,
    guide_details_open: bool,
    guide_files_open: HashSet<String>,
    // Composer.
    composer_open: bool,
    composer_mode: review::Mode,
    drafts: Entity<review::ReviewDrafts>,
    comment_field: Entity<CompletingTextarea>,
    review_field: Entity<CompletingTextarea>,
    comment_submitting: Option<&'static str>,
    review_pending: bool,
    verdict: Option<String>,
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
        let drafts = review::drafts(cx);
        // The scope is not known until the detail reads; the fields start without completions
        // and take them when it lands (`set_scope`).
        let (comment_field, comment_sub) = textarea::make(
            (3, 12),
            t("Leave a comment"),
            None,
            Frame::Default,
            window,
            cx,
            |this: &mut Self, event, window, cx| this.on_comment_field(event, window, cx),
        );
        let (review_field, review_sub) = textarea::make(
            (3, 12),
            t("Summarize your review (optional)"),
            None,
            Frame::Default,
            window,
            cx,
            |this: &mut Self, event, window, cx| this.on_review_field(event, window, cx),
        );
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| this.rebuild(cx)),
            cx.observe(&stores.shell, |_, _, cx| cx.notify()),
            cx.observe(&drafts, |this, _, cx| this.rebuild(cx)),
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            comment_sub,
            review_sub,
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
            header_width: Default::default(),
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
            code_rows: Rc::default(),
            code_items: Rc::default(),
            expanded: HashSet::new(),
            commit_scope: None,
            commit_menu_shown: 0,
            draft: None,
            line_selection: Default::default(),
            selection_path: None,
            shown_threads: HashSet::new(),
            code_thread_open: HashMap::new(),
            replying: None,
            reply_pending: false,
            thread_pages: HashMap::new(),
            loading_more: HashSet::new(),
            viewed_anchor: None,
            title_editor: None,
            title_saving: None,
            title_failed: None,
            description_editor: None,
            description_saving: None,
            description_draft: None,
            comment_editor: None,
            reactions: ReactionState::default(),
            resolving: HashSet::new(),
            seen_head: None,
            default_branch: None,
            _freshness_close: None,
            stack_pending: false,
            handoff: None,
            acting_env: None,
            guide_scroll: ScrollHandle::new(),
            guide_focus: cx.focus_handle(),
            guide_width: Rc::new(Cell::new(px(0.))),
            guide_rail_open: false,
            guide_details_open: false,
            guide_files_open: HashSet::new(),
            composer_open: false,
            composer_mode: review::Mode::Comment,
            drafts,
            comment_field,
            review_field,
            comment_submitting: None,
            review_pending: false,
            verdict: None,
            linked_threads: Vec::new(),
            picker: None,
            _subscriptions: subscriptions,
        };
        if tab == Tab::Code {
            this.enter_code(cx);
        }
        if tab == Tab::Guide {
            this.enter_guide(cx);
        }
        this.rebuild(cx);
        this
    }

    /// Shown again: reads again when the last read is old (`useLiveRefresh`).
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        let reference = self.reference.clone();
        self.store.update(cx, |store, cx| store.ensure(&reference, cx));
        // A guide run is not polled; showing the panel again reads where it got to, once the
        // last read is old (the panel shows on every frame of its tab).
        if self.tab == Tab::Guide || self.guide_running(cx) {
            self.store.update(cx, |store, cx| store.ensure_guide(&reference, cx));
        }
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
        self.rebuild_code(cx);
        if let Some(detail) = self.detail(cx) {
            self.sync_seen_head(&detail, cx);
            self.sync_scopes(&detail, cx);
            if detail.capabilities.stacks == Some(true) {
                let reference = self.reference.clone();
                self.store.update(cx, |store, cx| store.ensure_stack(&reference, cx));
            }
            self.ensure_default_branch(&detail, cx);
            if self.tab == Tab::Code && detail.capabilities.viewed_files.is_some() {
                let reference = self.reference.clone();
                self.store.update(cx, |store, cx| store.ensure_files_viewed(&reference, cx));
            }
        }
        cx.notify();
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        guide::set_shown(&self.reference, tab == Tab::Guide, cx);
        self.tab = tab;
        self.menus.close();
        if tab == Tab::Code {
            self.enter_code(cx);
            self.rebuild(cx);
        }
        if tab == Tab::Guide {
            self.enter_guide(cx);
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

    /// The Guide reads its guide, and the diff its excerpts come from.
    fn enter_guide(&mut self, cx: &mut Context<Self>) {
        guide::set_shown(&self.reference, true, cx);
        let reference = self.reference.clone();
        self.store.update(cx, |store, cx| {
            store.load_guide(&reference, cx);
            store.ensure_diff(&reference, cx);
        });
    }

    /// The tabs the panel offers (`isTabAvailable`).
    fn tabs(&self, detail: &Detail, cx: &App) -> Vec<Tab> {
        let mut tabs = vec![Tab::Summary];
        if self.guides_enabled(cx) {
            tabs.push(Tab::Guide);
        }
        tabs.push(Tab::Timeline);
        if detail.capabilities.diff {
            tabs.push(Tab::Code);
        }
        tabs
    }

    /// `refreshDetail`: the detail and its activity again, as a write that changed them.
    fn refresh_activity(&mut self, cx: &mut Context<Self>) {
        let reference = self.reference.clone();
        self.store.update(cx, |store, cx| store.load(&reference, true, cx));
    }

    /// `checksStale`: the list's rollup ran ahead of the detail's checks. Nothing here reads a
    /// rollup apart from the detail, so its checks are the latest.
    fn checks_stale(&self, _: &App) -> bool {
        false
    }

    /// The completion scope every field of this panel shares (`pullRequestCompletionScope`).
    fn sync_scopes(&mut self, detail: &Detail, cx: &mut Context<Self>) {
        let scope = textarea::scope_for(&detail.project_id, crate::model::pr_review::completion_support(detail));
        for field in [self.comment_field.clone(), self.review_field.clone()] {
            let scope = scope.clone();
            field.update(cx, |field, cx| field.set_scope(scope, cx));
        }
    }

    /// `PullRequestReactionBar` for a comment.
    fn reaction_bar_for(&self, subject: &str, reactions: &[crate::model::change_request::Reaction], can_react: bool, cx: &mut Context<Self>) -> Option<Div> {
        let shown = self.reactions.shown(subject, reactions);
        let id = format!("pr-react-{subject}");
        let view = cx.entity().downgrade();
        let (subject_react, snapshot) = (subject.to_owned(), reactions.to_vec());
        let on_react: editing::OnReact = Rc::new(move |content, reacted, _, cx| {
            let _ = view.update(cx, |this, cx| this.react(&subject_react, &snapshot, &content, reacted, cx));
        });
        let view = cx.entity().downgrade();
        let picker = subject.to_owned();
        let on_picker: editing::OnPicker = Rc::new(move |_, cx| {
            let _ = view.update(cx, |this, cx| {
                this.reactions.picker = if this.reactions.picker.as_deref() == Some(&picker) { None } else { Some(picker.clone()) };
                cx.notify();
            });
        });
        editing::reaction_bar(&id, &shown, can_react, &self.reactions.anchors, on_react, on_picker, cx)
    }

    /// `pullRequests.setReaction`: the pill moves at once; a refusal puts it back.
    fn react(&mut self, subject: &str, reactions: &[crate::model::change_request::Reaction], content: &str, reacted: bool, cx: &mut Context<Self>) {
        self.reactions.picker = None;
        self.reactions.press(subject, reactions, content, reacted);
        let (subject, content_owned) = (subject.to_owned(), content.to_owned());
        let view = cx.entity().downgrade();
        store::call(
            "pullRequests.setReaction",
            self.reference.with(json!({"subjectId": subject, "content": content, "reacted": reacted})),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    match result {
                        Ok(_) => this.refresh_activity(cx),
                        Err(_) => {
                            this.reactions.refused(&subject, &content_owned);
                            this.stores.show_toast(Toast::error(t("The reaction could not be saved")), cx);
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    /// The description's editor (`setBodyScope`).
    fn edit_description(&mut self, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let term = model::term(&detail.provider);
        let scope = textarea::scope_for(&detail.project_id, crate::model::pr_review::completion_support(&detail));
        let placeholder = t_with(
            "Describe this {term, select, mr {merge request} cr {change request} other {pull request}}",
            &[("term", term.kind())],
        );
        let editor = cx.new(|cx| MarkdownEditor::new("pr-description-editor", body, Some(&placeholder), scope, true, window, cx));
        let subscription = cx.subscribe(&editor, |this, editor, event: &EditorEvent, cx| match event {
            EditorEvent::Cancel => {
                this.description_editor = None;
                cx.notify();
            }
            EditorEvent::Save(body) => this.save_description(body.clone(), editor, cx),
        });
        self.description_editor = Some((editor, subscription));
        cx.notify();
    }

    /// `saveDescription`: the new body shows while the host takes it; a refusal keeps the
    /// editor open with what was typed.
    fn save_description(&mut self, body: String, editor: Entity<MarkdownEditor>, cx: &mut Context<Self>) {
        if self.description_saving.is_some() || self.description_draft.as_ref().is_some_and(|d| d.saves > 0) {
            return;
        }
        self.description_saving = Some(body.clone());
        editor.update(cx, |editor, cx| editor.set_saving(true, cx));
        let view = cx.entity().downgrade();
        store::call(
            "pullRequests.update",
            self.reference.with(json!({"body": body})),
            move |result, cx| {
                editor.update(cx, |editor, cx| editor.set_saving(false, cx));
                let _ = view.update(cx, |this, cx| {
                    this.description_saving = None;
                    match result {
                        Ok(_) => this.description_editor = None,
                        Err(_) => {
                            this.stores.show_toast(Toast::error(t("Could not save the description")), cx);
                        }
                    }
                    this.refresh_activity(cx);
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// `toggleTask`: a ticked task box rewrites its marker and saves the description.
    fn toggle_task(&mut self, marker: usize, checked: bool, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let description = self.shown_description(&detail);
        let body = crate::ui::markdown::tasks::set_checked(&description, marker, checked);
        if body == description {
            return;
        }
        let key = detail.url.clone();
        self.description_draft = Some(crate::model::pr_review::start_description_save(
            self.description_draft.as_ref(),
            &key,
            detail.observed_at,
            body.clone(),
        ));
        let view = cx.entity().downgrade();
        store::call(
            "pullRequests.update",
            self.reference.with(json!({"body": body})),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    let saved = result.is_ok();
                    this.description_draft =
                        crate::model::pr_review::settle_description_save(this.description_draft.take(), &key, saved);
                    if !saved {
                        this.stores.show_toast(Toast::error(t("Could not save the description")), cx);
                    }
                    if this.description_draft.as_ref().is_none_or(|d| d.saves == 0) {
                        this.refresh_activity(cx);
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    /// The description as this client last wrote it, else the host's.
    fn shown_description(&self, detail: &Detail) -> String {
        self.description_saving
            .clone()
            .or_else(|| self.description_draft.as_ref().and_then(|d| d.body.clone()))
            .unwrap_or_else(|| detail.body.clone())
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
                            .tooltip(tip(t_with("Open {repository} repository", &[("repository", &repository)])))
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

    /// `@max-[30rem]/pr-header:hidden` (`rem` 30) and `@max-[35rem]` (35): the header is
    /// narrower than that, so its buttons drop their labels.
    pub(super) fn header_narrower(&self, rem: f32) -> bool {
        self.header_width.get().is_some_and(|width| width < px(rem * 16.))
    }

    fn render_primary(&self, detail: &Detail, checks: Option<&str>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let narrow = self.header_narrower(30.);
        let pending = self.slot(cx).and_then(|s| s.action.clone());
        let busy = pending.is_some();
        let method = self.merge_method(detail, cx);
        let armed_label = detail
            .auto_merge_method
            .as_deref()
            .map_or_else(|| t("Auto-merge"), model::auto_merge_label);
        let primary = model::primary_control(detail, checks, self.stack_owns_merge(detail, cx));
        let blocked = self.merge_blocked_reason(detail, cx);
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
                .tooltip(tip(t_with(
                    "{label}: the host will merge this on its own once its requirements are met",
                    &[("label", &armed_label)],
                )))
                .child(lucide(Lucide::GitMerge).size(px(14.)))
                .when(!narrow, |d| d.child(armed_label.clone()))
                .into_any_element()
        };
        let mut out = Vec::new();
        if auto_armed && primary != Some(Primary::AutoMergeArmed) {
            out.push(info_badge());
        }
        match primary {
            Some(Primary::Resolve) => {
                let preparing = self.handoff.as_deref() == Some("conflicts");
                let label = if preparing { t("Preparing...") } else { t("Resolve conflicts") };
                let enabled = self.handoff.is_none() && self.can_fix(cx);
                let shown = if narrow { String::new() } else { label.clone() };
                out.push(
                    parts::xs_button("pr-resolve-conflicts", Some(Lucide::TriangleAlert), shown, Variant::DestructiveOutline, enabled, cx)
                        .tooltip(tip(label))
                        .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.resolve_conflicts(window, cx))))
                        .into_any_element(),
                );
            }
            Some(Primary::Ready) => out.push(
                parts::xs_button(
                    "pr-ready",
                    Some(Lucide::GitPullRequestArrow),
                    if narrow { String::new() } else { t_jsx("Ready for review") },
                    Variant::Primary,
                    !busy,
                    cx,
                )
                .tooltip(tip(t("Ready for review")))
                .when(!busy, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.perform("ready", None, cx)))
                })
                .into_any_element(),
            ),
            Some(primary @ (Primary::Merge | Primary::EnableAutoMerge)) => {
                let (key, idle, pending_label, confirm) = if primary == Primary::Merge {
                    ("merge", model::merge_method_label(&method), t("Merging..."), t("Confirm merge?"))
                } else {
                    ("enable-auto-merge", model::auto_merge_label(&method), t("Enabling..."), t("Confirm auto-merge?"))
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
                        if narrow { String::new() } else { label.clone() },
                        Variant::Primary,
                        !busy,
                        cx,
                    )
                    .tooltip(tip(blocked.map(t).unwrap_or(label)))
                    .when(!busy && blocked.is_none(), |b| {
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
            t_with(
                "Refreshing {term, select, mr {merge request} cr {change request} other {pull request}}",
                &[("term", term.kind())],
            )
        } else {
            t_with(
                "More {term, select, mr {merge request} cr {change request} other {pull request}} actions",
                &[("term", term.kind())],
            )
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
        let primary = model::primary_control(detail, checks, self.stack_owns_merge(detail, cx));
        let single = self.merge_blocked_reason(detail, cx).is_none();
        let allowed = detail.allowed_merge_methods();
        let method = self.merge_method(detail, cx);
        let conflicting = detail.conflicting();
        let auto_armed = detail.state == "open" && detail.auto_merge_enabled == Some(true);
        let shows_draft_toggle = detail.state == "open"
            && detail.can(if detail.is_draft { "ready" } else { "draft" })
            && !(detail.is_draft && primary == Some(Primary::Ready));
        let shows_auto_merge = single
            && detail.state == "open"
            && ((auto_armed && detail.can("disable-auto-merge"))
                || (!auto_armed
                    && primary != Some(Primary::EnableAutoMerge)
                    && !detail.is_draft
                    && !conflicting
                    && detail.can("enable-auto-merge")
                    && !allowed.is_empty()));
        let shows_merge_now = single
            && detail.state == "open"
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
            t("Unlink from this thread")
        } else if thread.is_some() {
            t("Link to this thread")
        } else {
            t("Link to thread")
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
                crate::i18n::t_jsx_ctx("Refresh", "verb, menu item"),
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
        // The hand-offs: a question, an explanation, fixes, and the review guide.
        let handoff = self.handoff.clone();
        let free = handoff.is_none();
        let attaches = self.attach_target(cx).is_some();
        let described = |id: &'static str, icon: AnyElement, title: String, hint: String, enabled: bool, cx: &App| {
            crate::ui::pages::item(id, false, enabled, cx)
                .items_start()
                .child(div().mt_1().w(px(14.)).flex_none().child(icon))
                .child(
                    v_flex()
                        .min_w_0()
                        .child(title)
                        .child(div().tw_xs().text_color(theme.muted_foreground).child(hint)),
                )
        };
        panel = panel.child(
            described(
                "pr-menu-ask",
                svg().path("icons/message-circle-question.svg").size(px(14.)).text_color(theme.foreground).into_any_element(),
                if handoff.as_deref() == Some("ask") { t("Opening...") } else { t("Ask a question") },
                if attaches {
                    t_with(
                        "Adds the {term, select, mr {merge request} cr {change request} other {pull request}} to this thread's composer.",
                        &[("term", term.kind())],
                    )
                } else {
                    t_with(
                        "Opens a thread that knows which {term, select, mr {merge request} cr {change request} other {pull request}} you mean.",
                        &[("term", term.kind())],
                    )
                },
                free,
                cx,
            )
            .when(free, |row| row.on_click(cx.listener(|this, _, window, cx| this.ask_about(window, cx)))),
        );
        panel = panel.child(
            described(
                "pr-menu-explain",
                icon(Lucide::BookOpen),
                if handoff.as_deref() == Some("explain") {
                    t("Opening...")
                } else {
                    t_with(
                        "Explain this {term, select, mr {MR} cr {change request} other {PR}}",
                        &[("term", term.kind())],
                    )
                },
                t_jsx("A walk through the diff and what to read closely."),
                free,
                cx,
            )
            .when(free, |row| row.on_click(cx.listener(|this, _, window, cx| this.explain(window, cx)))),
        );
        let can_fix = self.can_fix(cx);
        let (_, _, fix_findings) = self.handoff_labels(cx);
        panel = panel.child(
            parts::menu_row(
                "pr-menu-fix",
                Some(icon(Lucide::Hammer)),
                if handoff.as_deref() == Some("findings") { t("Preparing...") } else { fix_findings },
                false,
                free && can_fix,
                cx,
            )
            .when(free && can_fix, |row| row.on_click(cx.listener(|this, _, window, cx| this.fix_findings(window, cx)))),
        );
        if self.guides_enabled(cx) {
            let running = self.guide_running(cx);
            let written = self.slot(cx).and_then(|s| s.guide.as_ref()).is_some_and(|g| g.guide.is_some());
            panel = panel.child(
                parts::menu_row(
                    "pr-menu-guide",
                    Some(icon(Lucide::ScrollText)),
                    if running { t("Writing guide...") } else if written { t("Rewrite guide") } else { t("Write guide") },
                    false,
                    !running,
                    cx,
                )
                .when(!running, |row| {
                    row.on_click(cx.listener(|this, _, _, cx| {
                        this.menus.close();
                        this.write_guide(cx);
                    }))
                }),
            );
        }
        panel = panel.children(self.render_acting_picker(detail, cx));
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
                        if detail.is_draft { t("Ready for review") } else { t("Convert to draft") },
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
                        if armed { t("Confirm merge?") } else { t("Merge now") },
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
                    parts::menu_row("pr-menu-auto-off", Some(icon(Lucide::GitMerge)), t_jsx("Disable auto-merge"), false, !busy, cx)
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
                        if armed { t("Confirm auto-merge?") } else { t("Enable auto-merge") },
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
            parts::menu_row("pr-menu-copy-link", Some(icon(Lucide::Link)), t_jsx("Copy link"), false, true, cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.menus.close();
                    this.copy("link", url.clone(), cx);
                }),
            ),
        );
        let number = format!("#{}", detail.number);
        panel = panel.child(
            parts::menu_row(
                "pr-menu-copy-number",
                Some(icon(Lucide::Copy)),
                t_text("Copy <Branch>PR</Branch> number", &[], Some(term.kind())),
                false,
                true,
                cx,
            )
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
                    if armed {
                        t("Confirm close?")
                    } else {
                        t_with(
                            "Close {term, select, mr {merge request} cr {change request} other {pull request}}",
                            &[("term", term.kind())],
                        )
                    },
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
                parts::menu_row(
                    "pr-menu-reopen",
                    Some(icon(Lucide::GitPullRequestArrow)),
                    t_text("Reopen <Branch>pull request</Branch>", &[], Some(term.kind())),
                    false,
                    !busy,
                    cx,
                )
                    .when(!busy, |row| {
                        row.on_click(cx.listener(|this, _, _, cx| this.perform("reopen", None, cx)))
                    }),
            );
        } else if detail.state == "merged" && detail.can("revert") {
            let armed = self.armed == Some("revert");
            panel = panel.child(popup::separator(cx)).child(
                parts::menu_row("pr-menu-revert", Some(icon(Lucide::RotateCcw)), if armed { t("Confirm revert?") } else { t("Revert changes") }, armed, !busy, cx)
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
            let label = if pending.as_deref() == Some("delete-branch") { t("Deleting branch...") } else { t("Delete branch") };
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
                            let description = t_with(
                                "This deletes {branch} from {repository}. Local branches and worktrees are not changed.",
                                &[("branch", &branch), ("repository", &repository)],
                            );
                            parts::open_confirm(
                                crate::ui::dialog::Confirm {
                                    title: t_with("Delete branch {branch}?", &[("branch", &branch)]).into(),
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

    fn render_header_body(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
            .child(t_text("updated {1}", &[&crate::ui::pages::ago(&detail.updated_at)], None));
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
                .tooltip(tip(if copied { t("Checkout command copied") } else { t("Copy checkout command") }))
                .child(div().truncate().child(if copied { t("Copied") } else { command }))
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
            .child(self.render_title(detail, window, cx))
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
                            .child(self.render_base_branch(detail, cx))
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
                                        t("Branch name copied")
                                    } else {
                                        t_with(
                                            "Copy {term, select, mr {merge request} cr {change request} other {pull request}} branch",
                                            &[("term", self.term(cx).kind())],
                                        )
                                    }))
                                    .child(div().truncate().child(if head_copied { t("Copied") } else { head.clone() }))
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
                                    .child(t_with(
                                        "{count, plural, one {{formatted} file} other {{formatted} files}}",
                                        &[
                                            ("count", &files.to_string()),
                                            ("formatted", &crate::i18n::number_in(files, "en-US")),
                                        ],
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
        let tabs = self.tabs(detail, cx);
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
                        if armed { t("Confirm approve?") } else { t("Approve workflows to run") },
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
            Tab::Code | Tab::Guide => div().into_any_element(),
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
                                .child(t_jsx("Details"))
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
                div().tw_xs().text_color(theme.muted_foreground).child(t_jsx("No checks reported")).into_any_element()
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
                    parts::xs_button("pr-checks-all", None, if show_all { t("Show less") } else { t("Show all") }, Variant::Ghost, true, cx)
                        .mt_1()
                        .self_start()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.menus.sub = if show_all { None } else { Some("all-checks".into()) };
                            cx.notify();
                        })),
                )
            })
    }

    /// The reaction picker open on one subject, above its trigger.
    fn render_reaction_picker(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let subject = self.reactions.picker.clone()?;
        let target = self.reactions.anchors.get(&format!("pr-react-{subject}-react"))?;
        let activity = self.slot(cx).and_then(|s| s.activity.clone()).unwrap_or_default();
        let reactions = activity
            .comments
            .iter()
            .find(|c| c.id == subject)
            .map(|c| c.reactions.clone())
            .or_else(|| {
                activity
                    .threads()
                    .iter()
                    .flat_map(|t| t.comments.clone())
                    .find(|c| c.id == subject)
                    .map(|c| c.reactions)
            })
            .or_else(|| {
                self.thread_pages.values().flat_map(|(c, _)| c).find(|c| c.id == subject).map(|c| c.reactions.clone())
            })
            .unwrap_or_default();
        let _ = detail;
        let shown = self.reactions.shown(&subject, &reactions);
        let view = cx.entity().downgrade();
        let subject_react = subject.clone();
        let on_react: editing::OnReact = Rc::new(move |content, reacted, _, cx| {
            let _ = view.update(cx, |this, cx| this.react(&subject_react, &reactions, &content, reacted, cx));
        });
        let panel = editing::reaction_picker(&format!("pr-react-{subject}"), &shown, on_react, cx);
        let view = cx.entity().downgrade();
        Some(
            editing::popover_above(
                target,
                panel,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.reactions.picker = None;
                        cx.notify();
                    });
                },
                window,
            )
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
        if open.as_ref() == "pr-freshness" {
            // `openOnHover`: a popover with no backdrop, open while the pointer is over either.
            let panel = self.render_freshness_popover(detail, cx);
            return Some(
                deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .attach(target, Anchor::BottomLeft)
                        .offset(point(px(0.), px(4.)))
                        .child(div().occlude().child(panel)),
                )
                .with_priority(4)
                .into_any_element(),
            );
        }
        let (panel, align_end) = match open.as_ref() {
            "pr-actions" => (self.render_actions_menu(detail, checks, cx).into_any_element(), true),
            "pr-checks" => (self.render_checks_popover(checks.unwrap_or("pending"), cx).into_any_element(), false),
            "pr-comment-filter" => (self.render_comment_filter(cx).into_any_element(), true),
            "pr-reviewers" | "pr-labels" => (self.render_picker(window, cx).into_any_element(), false),
            "pr-checkout" => (self.render_checkout_menu(detail, cx).into_any_element(), true),
            "pr-stack" => (self.render_stack_menu(detail, cx).into_any_element(), false),
            "pr-commit-scope" => (self.render_commit_menu(cx).into_any_element(), false),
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
        // A guide notice's Open guide asked for this tab; an unavailable tab falls back.
        if guide::take_open_request(&self.reference, cx) && self.guides_enabled(cx) {
            self.select_tab(Tab::Guide, cx);
        }
        if !self.tabs(&detail, cx).contains(&self.tab) {
            self.tab = Tab::Summary;
        }
        let condensed = match self.tab {
            Tab::Summary => f32::from(-self.summary_scroll.offset().y) > 140.,
            Tab::Guide => f32::from(-self.guide_scroll.offset().y) > 140.,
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
                        .child(t("Private")),
                ),
            );
        }
        controls = controls
            .children(self.render_stack_controls(&detail, state, cx))
            .children(self.render_primary(&detail, state, cx))
            .children(self.render_checkout_trigger(&detail, cx))
            .child(self.render_menu_trigger(&detail, cx));
        let recorder = self.header_width.clone();
        let header = v_flex()
            .w_full()
            .flex_none()
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .child(
                h_flex()
                    .relative()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                if recorder.get() != Some(bounds.size.width) {
                                    recorder.set(Some(bounds.size.width));
                                    window.refresh();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(self.render_crumbs(&detail, condensed, cx))
                    .child(controls),
            )
            .child(if condensed {
                self.render_condensed(&detail, window, cx)
            } else {
                self.render_header_body(&detail, window, cx)
            })
            .children(self.render_new_commits(&detail, cx))
            .child(self.render_tab_bar(&detail, state, cx));
        let body = match self.tab {
            Tab::Summary => self.render_summary(&detail, window, cx),
            Tab::Guide => self.render_guide(&detail, window, cx),
            Tab::Timeline => self.render_timeline(&detail, window, cx),
            Tab::Code => self.render_code(&detail, window, cx),
        };
        let composer = self.render_composer(&detail, window, cx);
        let menus = self.render_menus(&detail, state, window, cx);
        let picker = self.render_reaction_picker(&detail, window, cx);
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
            .children(picker)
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
