//! The Code tab (`PullRequestCodeTab.tsx`): the pull request's diff as the Diff surface draws
//! one (`ui::diff`), under the tab's toolbar: the commit scope (`All commits` or one commit),
//! file count, totals, the viewed count and expand-all. Each file header carries its Viewed
//! mark (`FileViewedToggle`); each line a comment button (the gutter utility), and under a
//! line its review threads (`ReviewThreadCard`, `InlineReviewThreads`), pending review comments
//! (`PendingReviewCommentCard`) and the draft being written (`DiffCommentAnnotation`).

use super::editing::{EditorEvent, MarkdownEditor};
use super::textarea::{self, CompletingTextarea, Frame, TextareaEvent};
use super::{PullRequestDetailView, parts};
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::model::change_request::{Detail, ReviewThread, ThreadComment};
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::model::diff::{DiffLine, DiffPreview, FileStat};
use crate::model::pr_review::{self as logic, CodeRow, LineMeta, PendingComment, RowPoint, RowSide};
use crate::state::{Stores, Toast};
use crate::ui::dialog::Variant;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// `COMMIT_PAGE_SIZE`.
const COMMIT_PAGE: usize = 10;

/// `diffLayout`, which the Diff surface's stacked/split toggle also sets.
pub fn split(stores: &Stores, cx: &App) -> bool {
    crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "diffLayout") == json!("split")
}

fn wrap(stores: &Stores, cx: &App) -> bool {
    crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "wordWrap")
        .as_bool()
        .unwrap_or(true)
}

/// A row of the Code tab's list: a diff line, or the notes under one.
#[derive(Clone, Debug, PartialEq)]
pub enum CodeItem {
    Row(usize),
    Notes { row: usize, anchors: Vec<(String, u64, &'static str)> },
}

/// Where a draft comment is being written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Code,
    /// A guide excerpt, by its key.
    Guide(String),
}

/// `DraftAnchor`: the line a comment is being written on, and its text.
pub struct Draft {
    pub meta: LineMeta,
    /// A ranged comment's first line (`startPosition`).
    pub start_position: Option<Value>,
    pub place: Place,
    pub field: Entity<CompletingTextarea>,
    _subscription: Subscription,
}

impl Draft {
    pub fn anchor(&self) -> Option<(String, u64, &'static str)> {
        let position = self.meta.position()?;
        logic::position_anchor(&position).map(|(line, side)| (self.meta.path.clone(), line, side))
    }
}

/// Keeps a list's measured rows where the content did not change, so an edit below the fold
/// does not scroll the list away.
pub fn splice_list<T: PartialEq>(list: &ListState, old: &[T], new: &[T]) {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    if prefix == old.len() && old.len() == new.len() {
        return;
    }
    list.splice(prefix..old.len() - suffix, new.len() - prefix - suffix);
}

impl PullRequestDetailView {
    fn toggle_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_owned());
        }
        self.rebuild(cx);
    }

    /// The diff the scope shows: the whole change, or the picked commit's.
    pub(super) fn scoped_diff(&self, cx: &App) -> (Option<Rc<DiffPreview>>, bool, Option<String>) {
        let slot = self.slot(cx);
        match &self.commit_scope {
            None => (
                slot.and_then(|s| s.diff.clone()),
                slot.is_some_and(|s| s.diff_pending),
                slot.and_then(|s| s.diff_error.clone()),
            ),
            Some(oid) => {
                let read = slot.and_then(|s| s.commit_diffs.get(oid));
                (
                    read.and_then(|r| r.diff.clone()),
                    read.is_none_or(|r| r.pending),
                    read.and_then(|r| r.error.clone()),
                )
            }
        }
    }

    /// The rows and the notes under them, from the scoped diff.
    pub(super) fn rebuild_code(&mut self, cx: &mut Context<Self>) {
        let (diff, _, _) = self.scoped_diff(cx);
        let rows = diff
            .as_ref()
            .map(|diff| {
                let paths: Vec<String> = diff.files.iter().map(|f| f.path.clone()).collect();
                logic::code_rows(&diff.lines(&self.expanded), &paths, split(&self.stores, cx))
            })
            .unwrap_or_default();
        let threads = if self.commit_scope.is_none() {
            self.slot(cx).and_then(|s| s.activity.clone()).map(|a| a.review_threads.clone()).unwrap_or_default()
        } else {
            Vec::new()
        };
        let pending = if self.commit_scope.is_none() { self.pending_comments(cx) } else { Vec::new() };
        let draft = self.draft.as_ref().filter(|d| d.place == Place::Code).and_then(Draft::anchor);
        let noted = |anchor: &(String, u64, &'static str)| {
            threads.iter().any(|t| {
                t.path.as_deref() == Some(anchor.0.as_str())
                    && t.line == Some(anchor.1)
                    && t.side.as_deref().unwrap_or("right") == anchor.2
            }) || pending.iter().any(|c| {
                c.path == anchor.0 && logic::position_anchor(&c.position) == Some((anchor.1, anchor.2))
            }) || draft.as_ref() == Some(anchor)
        };
        let mut items = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            items.push(CodeItem::Row(index));
            let anchors: Vec<_> = row.anchors().into_iter().filter(|a| noted(a)).collect();
            if !anchors.is_empty() {
                items.push(CodeItem::Notes { row: index, anchors });
            }
        }
        if *self.code_rows != rows || *self.code_items != items {
            splice_list(&self.code_list, &self.code_items, &items);
            self.code_rows = Rc::new(rows);
            self.code_items = Rc::new(items);
        }
    }

    pub(super) fn set_commit_scope(&mut self, oid: Option<String>, cx: &mut Context<Self>) {
        self.menus.close();
        if self.commit_scope == oid {
            cx.notify();
            return;
        }
        self.commit_scope = oid.clone();
        self.draft = None;
        self.line_selection.clear();
        if let Some(oid) = oid {
            let reference = self.reference.clone();
            self.store.update(cx, |store, cx| store.ensure_commit_diff(&reference, &oid, cx));
        }
        self.rebuild(cx);
    }

    /// `beginComment`: a draft opens under the line.
    pub(super) fn begin_comment(&mut self, meta: LineMeta, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let scope = textarea::scope_for(&detail.project_id, logic::completion_support(&detail))
            .filter(|_| detail.capabilities.review.inline_comment);
        let (field, subscription) = textarea::make(
            (2, 8),
            t("Add a comment…"),
            scope,
            Frame::Small,
            window,
            cx,
            |this: &mut Self, event, window, cx| match event {
                TextareaEvent::Change => cx.notify(),
                TextareaEvent::Submit if this.draft_reviews(cx) => this.add_draft_to_review(window, cx),
                TextareaEvent::Submit => this.add_draft_to_agent(window, cx),
                TextareaEvent::Cancel => this.cancel_draft(cx),
            },
        );
        field.update(cx, |field, cx| field.focus(window, cx));
        self.draft = Some(Draft { meta, start_position: None, place, field, _subscription: subscription });
        self.rebuild(cx);
    }

    /// A press on a line's comment button (the gutter utility); dragging extends it.
    fn press_line(&mut self, point: RowPoint, path: String, cx: &mut Context<Self>) {
        if self.selection_path.as_deref() != Some(path.as_str()) {
            self.line_selection.clear();
        }
        self.selection_path = Some(path);
        self.line_selection.press_utility(point);
        cx.notify();
    }

    fn drag_line(&mut self, point: RowPoint, path: &str, cx: &mut Context<Self>) {
        // A selection stays in its file, as Pierre's does.
        if self.line_selection.active() && self.selection_path.as_deref() == Some(path) && self.line_selection.drag(point) {
            cx.notify();
        }
    }

    /// The press ended: `beginComment` on the selected lines.
    fn release_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.line_selection.active() {
            return;
        }
        self.line_selection.release();
        let ranged = self.detail(cx).is_some_and(|d| d.capabilities.review.range_comment == Some(true));
        let anchor = self
            .line_selection
            .range
            .and_then(|(start, end)| logic::range_anchor(&self.code_rows, start, end, ranged));
        let Some(anchor) = anchor else {
            self.line_selection.clear();
            cx.notify();
            return;
        };
        self.begin_comment(anchor.meta, Place::Code, window, cx);
        if let Some(draft) = self.draft.as_mut() {
            draft.start_position = anchor.start_position;
        }
    }

    /// `canCommentOnLines`: the draft joins the review; else it goes to the agent.
    fn draft_reviews(&self, cx: &App) -> bool {
        let code = self.draft.as_ref().is_none_or(|d| d.place == Place::Code);
        !code || (self.commit_scope.is_none() && self.detail(cx).is_some_and(|d| d.capabilities.review.inline_comment))
    }

    /// `onAddToAgentSelection`: the selected lines and the request go to the agent
    /// (`addSelectionToAgent`), and the draft closes.
    pub(super) fn add_draft_to_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref().filter(|d| d.place == Place::Code) else { return };
        let Some(detail) = self.detail(cx) else { return };
        let request = draft.field.read(cx).value(cx).trim().to_owned();
        if request.is_empty() {
            return;
        }
        let comment = self
            .line_selection
            .range
            .and_then(|(start, end)| logic::selection_comment(&self.code_rows, start, end, detail.number, &request));
        self.draft = None;
        self.line_selection.clear();
        self.rebuild(cx);
        if let Some(comment) = comment {
            let handoff = logic::selection_handoff(&logic::Subject::of(&detail), comment, &request);
            self.start_ask(handoff, window, cx);
        }
    }

    pub(super) fn cancel_draft(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.line_selection.clear();
        self.rebuild(cx);
    }

    /// `onComment`: the draft joins the review as a pending comment.
    pub(super) fn add_draft_to_review(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref() else { return };
        let body = draft.field.read(cx).value(cx).trim().to_owned();
        let Some(position) = draft.meta.position() else { return };
        if body.is_empty() {
            return;
        }
        let comment = PendingComment {
            id: super::review::next_pending_id(),
            path: draft.meta.path.clone(),
            old_path: None,
            position,
            start_position: draft.start_position.clone(),
            body,
        };
        let key = self.review_key();
        self.drafts.update(cx, |drafts, cx| drafts.add(&key, comment, cx));
        self.draft = None;
        self.line_selection.clear();
        self.rebuild(cx);
    }

    pub(super) fn remove_pending(&mut self, id: &str, cx: &mut Context<Self>) {
        let key = self.review_key();
        let ids = vec![id.to_owned()];
        self.drafts.update(cx, |drafts, cx| drafts.remove(&key, &ids, cx));
        self.rebuild(cx);
    }

    /// `setFileViewed`: a shift-press marks the run from the last file pressed.
    fn set_file_viewed(&mut self, path: &str, viewed: bool, extend: bool, cx: &mut Context<Self>) {
        let paths: Vec<String> = self
            .scoped_diff(cx)
            .0
            .map(|d| d.files.iter().map(|f| f.path.clone()).collect())
            .unwrap_or_default();
        let range = logic::viewed_range(&paths, path, if extend { self.viewed_anchor.as_deref() } else { None });
        self.viewed_anchor = Some(path.to_owned());
        if viewed {
            for path in &range {
                self.expanded.remove(path);
            }
        }
        let reference = self.reference.clone();
        self.store.update(cx, |store, cx| store.set_files_viewed(&reference, range, viewed, cx));
        self.rebuild(cx);
    }

    pub(super) fn render_code(&mut self, detail: &Detail, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (diff, pending, error) = self.scoped_diff(cx);
        let message = |text: String| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px_5()
                .tw_xs()
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(text)
                .into_any_element()
        };
        let toolbar = self.render_code_toolbar(detail, diff.as_deref(), cx);
        let Some(diff) = diff else {
            let body = match error {
                Some(error) if !pending => message(error),
                _ => message(t_with(
                    "Loading {term, select, mr {merge request} cr {change request} other {pull request}} diff...",
                    &[("term", self.term(cx).kind())],
                )),
            };
            return v_flex().size_full().child(toolbar).child(body).into_any_element();
        };
        if diff.files.is_empty() {
            let text = if self.commit_scope.is_none() {
                t_with(
                    "This {term, select, mr {merge request} cr {change request} other {pull request}} has no file changes.",
                    &[("term", self.term(cx).kind())],
                )
            } else {
                t("This commit has no file changes.")
            };
            return v_flex().size_full().child(toolbar).child(message(text)).into_any_element();
        }
        let rows = self.code_rows.clone();
        let items = self.code_items.clone();
        let wrap = wrap(&self.stores, cx);
        let view = cx.entity().downgrade();
        let toggle: crate::ui::diff::Toggle = {
            let view = view.clone();
            Rc::new(move |path: &str, cx: &mut App| {
                let path = path.to_owned();
                let _ = view.update(cx, |this, cx| this.toggle_file(&path, cx));
            })
        };
        let stats: Rc<Vec<FileStat>> = Rc::new(diff.files.clone());
        let split_view = split(&self.stores, cx);
        // `canSelectLines`: a selection can always go to the agent, so only a commit's diff and an
        // open draft hold it.
        let can_comment = self.commit_scope.is_none() && self.draft.is_none();
        let viewed_enabled = detail.capabilities.viewed_files.is_some();
        let detail = Rc::new(detail.clone());
        let body = list(self.code_list.clone(), move |index, window, cx| {
            let Some(view) = view.upgrade() else { return div().into_any_element() };
            match items.get(index) {
                Some(CodeItem::Row(row)) => {
                    let row = &rows[*row];
                    if let DiffLine::File { index: file, .. } = &row.line {
                        let Some(stat) = stats.get(*file).cloned() else { return div().into_any_element() };
                        let header = crate::ui::diff::DiffView::render_file(
                            &stat,
                            index,
                            matches!(row.line, DiffLine::File { expanded: true, .. }),
                            toggle.clone(),
                            cx,
                        );
                        if !viewed_enabled {
                            return header;
                        }
                        return view.update(cx, |this, cx| this.render_file_header(header, &stat.path, index, cx));
                    }
                    let file = |i: usize, _: &App| stats.get(i).cloned();
                    let (left, right) = view.read(cx).selected_halves(index, split_view);
                    let tint = crate::ui::diff::selection_tint(cx);
                    let line = crate::ui::diff::DiffView::render_line_tinted(
                        &row.line,
                        index,
                        wrap,
                        &file,
                        toggle.clone(),
                        (left.then_some(tint), right.then_some(tint)),
                        cx,
                    );
                    if !can_comment || (row.left.is_none() && row.right.is_none()) {
                        return line;
                    }
                    view.update(cx, |this, cx| this.render_commentable(line, row, index, cx))
                }
                Some(CodeItem::Notes { row, anchors }) => {
                    let row = rows[*row].clone();
                    let anchors = anchors.clone();
                    let detail = detail.clone();
                    view.update(cx, |this, cx| this.render_notes(&detail, &row, &anchors, window, cx))
                }
                None => div().into_any_element(),
            }
        })
        .size_full();
        v_flex()
            .size_full()
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| this.release_lines(window, cx)))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, window, cx| this.release_lines(window, cx)))
                    .child(body)
                    .child(crate::ui::widgets::scrollbar("pr-code-scrollbar", &self.code_list, cx)),
            )
            .into_any_element()
    }

    /// The tab's toolbar: commit scope, file count, totals, viewed count and expand-all.
    fn render_code_toolbar(&self, detail: &Detail, diff: Option<&DiffPreview>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let files = diff.map_or(0, |d| d.files.len());
        let (additions, deletions) = diff.map_or((0, 0), DiffPreview::totals);
        let all_open = files > 0 && diff.is_some_and(|d| d.files.iter().all(|f| self.expanded.contains(&f.path)));
        let commits = self.slot(cx).and_then(|s| s.activity.clone()).map(|a| a.commits.clone()).unwrap_or_default();
        let selected = self.commit_scope.as_ref().and_then(|oid| commits.iter().find(|c| &c.oid == oid));
        let mut left = h_flex().flex_1().min_w_0().gap_3().overflow_hidden();
        if !commits.is_empty() {
            let open = self.menus.is_open("pr-commit-scope");
            let label = selected.map_or_else(|| t("All commits"), |c| c.message_headline.clone());
            let secondary = theme.secondary;
            let hover = theme.secondary_hover;
            left = left.child(
                h_flex()
                    .id("pr-commit-scope-trigger")
                    .relative()
                    .min_w_0()
                    .max_w(px(256.))
                    .flex_shrink(999.)
                    .h(px(24.))
                    .px(px(7.))
                    .gap(px(6.))
                    .rounded(px(6.))
                    .bg(if open { hover } else { secondary })
                    .hover(move |s| s.bg(hover))
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.secondary_foreground)
                    .cursor_pointer()
                    .tooltip(tip(t_with("Diff scope: {scope}", &[("scope", &label)])))
                    .child(div().min_w_0().truncate().child(label))
                    .when_some(selected, |d, c| {
                        d.child(div().flex_none().font_family(theme.mono_font_family.clone()).child(c.oid.chars().take(7).collect::<String>()))
                    })
                    .child(lucide(Lucide::ChevronDown).size(px(14.)).flex_none().opacity(0.7))
                    .child(self.menus.anchors.recorder("pr-commit-scope"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menus.toggle("pr-commit-scope");
                        cx.notify();
                    })),
            );
        }
        let reported = selected.and_then(|c| c.changed_files).unwrap_or(if selected.is_some() { 0 } else { detail.changed_files });
        let count = (reported as usize).max(files);
        let mut segments = vec![div()
            .flex_none()
            .child(t_with(
                "{count, plural, one {{count} file} other {{count} files}}",
                &[("count", &crate::i18n::number(count))],
            ))
            .into_any_element()];
        let viewed = self.slot(cx).map(|s| s.files_viewed.clone()).unwrap_or_default();
        if detail.capabilities.viewed_files.is_some() && files > 0 {
            let store = detail.capabilities.viewed_files.as_deref();
            let shown = if store == Some("host") && self.commit_scope.is_none() && viewed.viewed_count() <= count {
                viewed.viewed_count()
            } else {
                diff.map_or(0, |d| d.files.iter().filter(|f| viewed.is_viewed(&f.path)).count())
            };
            let warning = crate::theme::extra(cx).warning_foreground;
            segments.push(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .child(div().flex_none().child(format!("{shown} / {count}")))
                    .child(div().truncate().child(if store == Some("environment") {
                        t_with("viewed in {app}", &[("app", "T3 Code")])
                    } else {
                        t_ctx("viewed", "files marked as viewed")
                    }))
                    .when(store == Some("environment"), |d| {
                        d.child(
                            div()
                                .id("pr-viewed-kept-here")
                                .flex_none()
                                .tooltip(tip(t_jsx("This host keeps no shared record of which files you have read, so these ticks are kept by this environment. They follow you between the apps connected to it, but the host's own web UI will not show them.")))
                                .child(lucide(Lucide::Info).size(px(14.)).text_color(theme.muted_foreground)),
                        )
                    })
                    .when_some(viewed.error.clone(), |d, error| {
                        d.child(
                            div()
                                .id("pr-viewed-error")
                                .flex_none()
                                .tooltip(tip(t_text(
                                    "The boxes below are whatever was last read, and empty if nothing has been read yet. {1}",
                                    &[&error],
                                    None,
                                )))
                                .child(lucide(Lucide::TriangleAlert).size(px(14.)).text_color(warning)),
                        )
                    })
                    .when(viewed.truncated, |d| {
                        d.child(
                            div()
                                .id("pr-viewed-truncated")
                                .flex_none()
                                .tooltip(tip(t_jsx("This change has more files than the host will report ticks for in one read, so the count is short and some boxes below start empty.")))
                                .child(lucide(Lucide::TriangleAlert).size(px(14.)).text_color(warning)),
                        )
                    })
                    .into_any_element(),
            );
        }
        if self.commit_scope.is_some() && detail.capabilities.review.inline_comment {
            segments.push(
                div()
                    .id("pr-commit-no-comments")
                    .flex_none()
                    .tooltip(tip(t_jsx("A comment is anchored to the whole change, so switch to All commits to write one.")))
                    .child(lucide(Lucide::MessageSquareOff).size(px(14.)))
                    .into_any_element(),
            );
        }
        segments.extend(parts::diff_stat(additions, deletions, cx).map(IntoElement::into_any_element));
        left = left.child(parts::meta_line(segments, cx).min_w_0());
        h_flex()
            .h(px(40.))
            .flex_none()
            .justify_between()
            .gap_2()
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .bg(theme.background)
            .px_4()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(left)
            .child(
                parts::xs_button(
                    "pr-code-expand",
                    None,
                    if all_open { t("Collapse all files") } else { t("Expand all files") },
                    Variant::GhostMuted,
                    files > 0,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let paths: Vec<String> = this
                        .scoped_diff(cx)
                        .0
                        .map(|d| d.files.iter().map(|f| f.path.clone()).collect())
                        .unwrap_or_default();
                    if all_open {
                        this.expanded.clear();
                    } else {
                        this.expanded.extend(paths);
                    }
                    this.rebuild(cx);
                })),
            )
            .into_any_element()
    }

    /// The scope menu: All commits, then the commits newest first, ten at a time.
    pub(super) fn render_commit_menu(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let mut commits = self.slot(cx).and_then(|s| s.activity.clone()).map(|a| a.commits.clone()).unwrap_or_default();
        commits.sort_by_key(|c| std::cmp::Reverse(crate::model::timestamp_ms(Some(&c.committed_date)).unwrap_or(0)));
        let mut panel = crate::ui::pages::menu_panel(220., cx).max_w(px(448.));
        let all = self.commit_scope.is_none();
        panel = panel.child(
            crate::ui::pages::item("pr-scope-all", false, true, cx)
                .child(crate::ui::pages::check_slot(all, cx))
                .child(t_jsx("All commits"))
                .on_click(cx.listener(|this, _, _, cx| this.set_commit_scope(None, cx))),
        );
        let shown = self.commit_menu_shown.max(COMMIT_PAGE);
        for commit in commits.iter().take(shown) {
            let checked = self.commit_scope.as_deref() == Some(commit.oid.as_str());
            let oid = commit.oid.clone();
            panel = panel.child(
                crate::ui::pages::item(SharedString::from(format!("pr-scope-{oid}")), false, true, cx)
                    .child(crate::ui::pages::check_slot(checked, cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                div()
                                    .id(SharedString::from(format!("pr-scope-title-{oid}")))
                                    .min_w_0()
                                    .truncate()
                                    .tooltip(tip(commit.message_headline.clone()))
                                    .child(commit.message_headline.clone()),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .flex_none()
                                    .font_family(theme.mono_font_family.clone())
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(commit.oid.chars().take(7).collect::<String>()),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.set_commit_scope(Some(oid.clone()), cx))),
            );
        }
        if commits.len() > shown {
            let left = commits.len() - shown;
            panel = panel.child(
                crate::ui::pages::item("pr-scope-more", false, true, cx)
                    .child(div().text_color(theme.muted_foreground).child(t_with(
                        "{count, plural, one {Show more ({count} left)} other {Show more ({count} left)}}",
                        &[("count", &crate::i18n::number(left))],
                    )))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.commit_menu_shown = this.commit_menu_shown.max(COMMIT_PAGE) + COMMIT_PAGE;
                        cx.notify();
                    })),
            );
        }
        panel
    }

    /// A file header with its Viewed mark at the end.
    fn render_file_header(&mut self, header: AnyElement, path: &str, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let viewed = self.slot(cx).map(|s| s.files_viewed.clone()).unwrap_or_default();
        let checked = viewed.is_viewed(path);
        let stale = viewed.is_stale(path);
        let path = path.to_owned();
        let primary = theme.primary;
        let warning = crate::theme::extra(cx).warning_foreground;
        h_flex()
            .w_full()
            .bg(theme.background)
            .child(div().flex_1().min_w_0().child(header))
            .child(
                h_flex()
                    .id(("pr-viewed", index))
                    .h(px(32.))
                    .w(px(72.))
                    .flex_none()
                    .gap(px(6.))
                    .pr_3()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if checked { primary } else { theme.input })
                            .when(checked, |d| d.bg(primary))
                            .when(checked, |d| d.child(lucide(Lucide::Check).size(px(12.)).text_color(theme.primary_foreground))),
                    )
                    .child(if stale {
                        div()
                            .id(("pr-viewed-changed", index))
                            .text_color(warning)
                            .tooltip(tip(t_jsx("This file has been pushed to since you marked it viewed.")))
                            .child(t_jsx_ctx("Changed", "file changed since viewed"))
                            .into_any_element()
                    } else {
                        div().child(t_jsx_ctx("Viewed", "file marked as viewed")).into_any_element()
                    })
                    .tooltip(tip(if stale {
                        t_ctx("Changed", "file changed since viewed")
                    } else {
                        t_ctx("Viewed", "file marked as viewed")
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.set_file_viewed(&path, !checked, event.modifiers().shift, cx)
                    })),
            )
            .into_any_element()
    }

    /// A code line with its comment button at the start of each side (the gutter utility); a
    /// press there selects the line and dragging over others extends the selection.
    fn render_commentable(&mut self, line: AnyElement, row: &CodeRow, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let group = SharedString::from(format!("pr-line-{index}"));
        let split = matches!(row.line, DiffLine::Pair { .. });
        let path = row.left.as_ref().or(row.right.as_ref()).map(|m| m.path.clone()).unwrap_or_default();
        let button = |name: &'static str, side: RowSide, cx: &mut Context<Self>| {
            let primary = theme.primary;
            let fg = theme.primary_foreground;
            let path = path.clone();
            div()
                .id(SharedString::from(format!("pr-line-comment-{index}-{name}")))
                .absolute()
                .top(px(2.))
                .size(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(transparent_black())
                .group_hover(group.clone(), move |s| s.bg(primary).text_color(fg))
                .child(lucide(Lucide::Plus).size(px(12.)))
                .tooltip(tip("Comment on this line"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.press_line((index, side), path.clone(), cx);
                    }),
                )
        };
        let half = |side: RowSide, cx: &mut Context<Self>| {
            let path = path.clone();
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(relative(0.5))
                .on_mouse_move(cx.listener(move |this, _, _, cx| this.drag_line((index, side), &path, cx)))
        };
        let mut wrapper = div().id(("pr-code-line", index)).relative().w_full().group(group.clone()).child(line);
        if split {
            wrapper = wrapper.child(half(RowSide::Left, cx).left_0()).child(half(RowSide::Right, cx).left(relative(0.5)));
            if row.left.is_some() {
                wrapper = wrapper.child(button("left", RowSide::Left, cx).left(px(1.)));
            }
            if row.right.is_some() {
                wrapper = wrapper.child(button("right", RowSide::Right, cx).left(relative(0.5)).ml(px(1.)));
            }
        } else if row.right.is_some() || row.left.is_some() {
            let drag_path = path.clone();
            wrapper = wrapper
                .on_mouse_move(cx.listener(move |this, _, _, cx| this.drag_line((index, RowSide::Right), &drag_path, cx)))
                .child(button("unified", RowSide::Right, cx).left(px(1.)));
        }
        wrapper.into_any_element()
    }

    /// Which halves of a row the selected lines cover (`data-selected-line`).
    fn selected_halves(&self, index: usize, split: bool) -> (bool, bool) {
        let Some(((low, low_side), (high, high_side))) = self.line_selection.ordered() else { return (false, false) };
        if index < low || index > high {
            return (false, false);
        }
        if !split {
            return (true, true);
        }
        let on = |side| low_side == side || high_side == side;
        (on(RowSide::Left), on(RowSide::Right))
    }

    /// The notes under a line: its conversations, pending comments and the draft.
    fn render_notes(&mut self, detail: &Detail, row: &CodeRow, anchors: &[(String, u64, &'static str)], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let _ = row;
        let threads: Vec<ReviewThread> = self
            .slot(cx)
            .and_then(|s| s.activity.clone())
            .map(|a| {
                a.review_threads
                    .iter()
                    .filter(|t| {
                        anchors.iter().any(|(path, line, side)| {
                            t.path.as_deref() == Some(path.as_str())
                                && t.line == Some(*line)
                                && t.side.as_deref().unwrap_or("right") == *side
                        })
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let pending: Vec<PendingComment> = self
            .pending_comments(cx)
            .into_iter()
            .filter(|c| {
                anchors
                    .iter()
                    .any(|(path, line, side)| c.path == *path && logic::position_anchor(&c.position) == Some((*line, *side)))
            })
            .collect();
        let draft_here = self
            .draft
            .as_ref()
            .filter(|d| d.place == Place::Code)
            .and_then(Draft::anchor)
            .is_some_and(|a| anchors.contains(&a));
        let mut column = v_flex().w_full().py_1();
        column = column.children(self.render_inline_threads(detail, &threads, window, cx));
        for comment in &pending {
            column = column.child(self.render_pending_card(comment, cx));
        }
        if draft_here {
            column = column.child(self.render_draft(cx));
        }
        column.into_any_element()
    }

    /// `PendingReviewCommentCard`.
    pub(super) fn render_pending_card(&self, comment: &PendingComment, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = comment.id.clone();
        v_flex()
            .mx_3()
            .my_2()
            .rounded(px(12.))
            .border_1()
            .border_dashed()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.background)
            .p_3()
            .tw_sm()
            .child(
                h_flex()
                    .gap_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(lucide(Lucide::MessageSquare).size(px(14.)))
                    .child(t_jsx("Pending. Sent when you submit the review"))
                    .child(div().flex_1())
                    .child(
                        parts::icon_xs_path(SharedString::from(format!("pr-pending-remove-{id}")), "icons/trash-2.svg", Variant::Ghost, cx)
                            .tooltip(tip(t("Discard this comment")))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_pending(&id, cx))),
                    ),
            )
            .child(div().mt_2().text_color(theme.foreground).child(comment.body.clone()))
            .into_any_element()
    }

    /// `DiffCommentAnnotation kind="draft"`: the field, its hint, Cancel, and Add to review with
    /// Add to agent beside it, or Add to agent alone where lines take no comments.
    pub(super) fn render_draft(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = self.draft.as_ref() else { return div().into_any_element() };
        let theme = cx.theme().clone();
        let empty = draft.field.read(cx).value(cx).trim().is_empty();
        let reviews = self.draft_reviews(cx);
        let code = draft.place == Place::Code;
        v_flex()
            .px_3()
            .py_2()
            .child(draft.field.clone())
            .child(
                h_flex()
                    .mt(px(6.))
                    .flex_wrap()
                    .gap_1()
                    .child(div().mr_auto().text_size(px(9.)).text_color(theme.muted_foreground.opacity(0.7)).child(t_jsx("⌘/Ctrl Enter to send")))
                    .child(
                        parts::xs_button("pr-draft-cancel", None, t_jsx("Cancel"), Variant::GhostMuted, true, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_draft(cx))),
                    )
                    .when(code && reviews, |row| {
                        row.child(
                            parts::xs_button("pr-draft-agent", None, t("Add to agent"), Variant::Outline, !empty, cx)
                                .when(!empty, |b| b.on_click(cx.listener(|this, _, window, cx| this.add_draft_to_agent(window, cx)))),
                        )
                    })
                    .child(
                        parts::xs_button("pr-draft-add", None, t(if reviews { "Add to review" } else { "Add to agent" }), Variant::Primary, !empty, cx)
                            .when(!empty, |b| {
                                b.on_click(cx.listener(move |this, _, window, cx| {
                                    if reviews {
                                        this.add_draft_to_review(window, cx)
                                    } else {
                                        this.add_draft_to_agent(window, cx)
                                    }
                                }))
                            }),
                    ),
            )
            .into_any_element()
    }

    /// `InlineReviewThreads`: resolved conversations wait behind their authors' avatars.
    fn render_inline_threads(&mut self, detail: &Detail, threads: &[ReviewThread], window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // A conversation seen open stays shown once resolved, so it does not vanish.
        for thread in threads.iter().filter(|t| !t.is_resolved) {
            self.shown_threads.insert(thread.id.clone());
        }
        let resolved: Vec<&ReviewThread> = threads.iter().filter(|t| t.is_resolved).collect();
        let expanded = resolved.iter().all(|t| self.shown_threads.contains(&t.id));
        let mut out = Vec::new();
        if !resolved.is_empty() {
            let mut authors: Vec<crate::model::change_request::Actor> = Vec::new();
            for comment in resolved.iter().flat_map(|t| &t.comments) {
                let login = comment.author.as_ref().map_or("ghost", |a| a.login.as_str());
                if !authors.iter().any(|a| a.login == login) {
                    authors.push(comment.author.clone().unwrap_or_else(|| crate::model::change_request::Actor { login: "ghost".into(), ..Default::default() }));
                }
            }
            let label = t_with(
                "{count, plural, =1 {Resolved conversation} other {{count} resolved conversations}}",
                &[("count", &crate::i18n::number(resolved.len()))],
            );
            let ids: Vec<String> = resolved.iter().map(|t| t.id.clone()).collect();
            let open_ids: Vec<String> = threads.iter().filter(|t| !t.is_resolved).map(|t| t.id.clone()).collect();
            let mut avatars = h_flex();
            for (index, author) in authors.iter().take(3).enumerate() {
                avatars = avatars.child(
                    div()
                        .when(index > 0, |d| d.ml(px(-4.)))
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().background)
                        .child(crate::ui::avatar::avatar(&author.login, author.avatar_url.as_deref(), 16., window, cx)),
                );
            }
            out.push(
                h_flex()
                    .justify_end()
                    .px_3()
                    .child(
                        div()
                            .id(SharedString::from(format!("pr-resolved-{}", ids.join(","))))
                            .cursor_pointer()
                            .rounded_full()
                            .tooltip(tip(label))
                            .child(avatars)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if expanded {
                                    this.shown_threads.retain(|id| !ids.contains(id) || open_ids.contains(id));
                                } else {
                                    this.shown_threads.extend(ids.iter().cloned());
                                }
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        for thread in threads {
            if thread.is_resolved && !self.shown_threads.contains(&thread.id) {
                continue;
            }
            out.push(self.render_thread_card(detail, thread, window, cx));
        }
        out
    }

    /// The comments the card shows: the thread's, then the pages read past its cursor.
    fn thread_comments(&self, thread: &ReviewThread) -> (Vec<ThreadComment>, Option<String>) {
        match self.thread_pages.get(&thread.id) {
            Some((comments, cursor)) => {
                let mut all = thread.comments.clone();
                for comment in comments {
                    if !all.iter().any(|c| c.id == comment.id) {
                        all.push(comment.clone());
                    }
                }
                (all, cursor.clone())
            }
            None => (thread.comments.clone(), thread.next_comments_cursor.clone()),
        }
    }

    /// `ReviewThreadCard`.
    fn render_thread_card(&mut self, detail: &Detail, thread: &ReviewThread, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = thread.id.clone();
        let expanded = self.code_thread_open.get(&id).copied().unwrap_or(true);
        let (comments, cursor) = self.thread_comments(thread);
        let count = thread.comment_count.unwrap_or(comments.len() as u64);
        let can_resolve = logic::can_resolve_thread(detail, thread.can_resolve);
        let can_reply = detail.capabilities.review.reply && detail.viewer_permissions.comment;
        let resolving = self.resolving.contains(&id);
        let foreground = theme.foreground;
        let (fix_label, _, _) = self.handoff_labels(cx);
        let can_fix = self.can_fix(cx);
        let finding = crate::model::pr_review::Finding::Thread(thread.clone());
        let fixing = self.handoff.as_deref() == Some(finding.key().as_str());
        let chat = self.attach_target(cx).is_some() && comments.iter().any(|c| crate::model::change_request::visible_body(&c.body).is_some());
        let mut header = h_flex()
            .flex_wrap()
            .gap_2()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(if thread.is_resolved {
                lucide(Lucide::CircleCheck).size(px(14.)).text_color(crate::theme::extra(cx).success_foreground).into_any_element()
            } else {
                lucide(Lucide::Circle).size(px(14.)).into_any_element()
            })
            .child(
                div()
                    .id(SharedString::from(format!("pr-thread-toggle-{id}")))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(foreground))
                    .child(format!(
                        "{} {}",
                        if thread.is_resolved {
                            t_ctx("Resolved", "review thread state")
                        } else {
                            t_ctx("Open", "review thread state")
                        },
                        t_with(
                            "{count, plural, one {{count} comment} other {{count} comments}}",
                            &[("count", &crate::i18n::number(count))],
                        )
                    ))
                    .on_click({
                        let id = id.clone();
                        cx.listener(move |this, _, _, cx| {
                            this.thread_toggles.insert(id.clone(), !expanded);
                            cx.notify();
                        })
                    }),
            )
            .when(thread.is_outdated, |d| d.child(t_jsx_ctx("Outdated", "review thread state")))
            .child(div().flex_1());
        if can_fix && !thread.is_resolved {
            header = header.child(
                parts::xs_button(SharedString::from(format!("pr-thread-fix-{id}")), Some(Lucide::Hammer), if fixing { t("Preparing...") } else { fix_label }, Variant::Ghost, self.handoff.is_none(), cx)
                    .when(self.handoff.is_none(), |b| b.on_click(cx.listener(move |this, _, window, cx| this.fix_finding(finding.clone(), window, cx)))),
            );
        }
        if chat {
            let thread_with = ReviewThread { comments: comments.clone(), ..thread.clone() };
            header = header.child(
                parts::xs_button(SharedString::from(format!("pr-thread-chat-{id}")), Some(Lucide::MessageSquarePlus), "Add to chat", Variant::Ghost, true, cx)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(first) = thread_with.comments.first() else { return };
                        let root = crate::model::change_request::Comment {
                            id: first.id.clone(),
                            kind: "review-comment".into(),
                            author: first.author.clone(),
                            body: first.body.clone(),
                            created_at: first.created_at.clone(),
                            url: first.url.clone(),
                            path: thread_with.path.clone(),
                            review_state: None,
                            reactions: Vec::new(),
                            can_edit: None,
                        };
                        this.add_to_chat(Some(thread_with.clone()), root, window, cx)
                    })),
            );
        }
        if can_resolve {
            let resolved = thread.is_resolved;
            let tid = id.clone();
            header = header.child(
                parts::xs_button(SharedString::from(format!("pr-thread-resolve-{id}")), None, if resolved { "Unresolve" } else { "Resolve" }, Variant::Ghost, !resolving, cx)
                    .when(!resolving, |b| b.on_click(cx.listener(move |this, _, _, cx| this.set_thread_resolved(&tid, !resolved, cx)))),
            );
        }
        let mut card = v_flex()
            .mx_3()
            .my_2()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.background)
            .px_3()
            .py(if expanded { px(12.) } else { px(4.) })
            .tw_sm()
            .shadow_sm()
            .child(header);
        if expanded {
            let can_react = logic::can_react(detail, "review-comment");
            let mut list = v_flex().mt_2().gap_3();
            for comment in &comments {
                list = list.child(self.render_thread_comment(detail, comment, can_react, window, cx));
            }
            card = card.child(list);
            if let Some(cursor) = cursor {
                let loading = self.loading_more.contains(&id);
                let tid = id.clone();
                card = card.child(
                    h_flex().mt_2().child(
                        parts::xs_button(SharedString::from(format!("pr-thread-more-{id}")), None, if loading { t("Loading...") } else { t("Load more comments") }, Variant::Ghost, !loading, cx)
                            .when(!loading, |b| b.on_click(cx.listener(move |this, _, _, cx| this.load_more_replies(&tid, &cursor, cx)))),
                    ),
                );
            }
            if can_reply {
                card = card.child(self.render_reply(&id, window, cx));
            }
        }
        card.into_any_element()
    }

    fn render_thread_comment(&mut self, detail: &Detail, comment: &ThreadComment, can_react: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let group = SharedString::from(format!("pr-thread-comment-{}", comment.id));
        let editable = logic::can_edit_comment(detail, "review-comment", comment.can_edit, comment.author.as_ref());
        let editing = self.comment_editor.as_ref().filter(|(cid, _, _)| *cid == comment.id).map(|(_, e, _)| e.clone());
        let reactions = self.reaction_bar_for(&comment.id, &comment.reactions, can_react, cx);
        let body: AnyElement = match editing {
            Some(editor) => div().mt_1().child(editor).into_any_element(),
            None => {
                let cid = comment.id.clone();
                let body = comment.body.clone();
                h_flex()
                    .mt_1()
                    .items_start()
                    .gap_1()
                    .child(div().min_w_0().flex_1().tw_sm().child(crate::ui::markdown::markdown(format!("pr-thread-comment:{}", comment.id), &comment.body)))
                    .when(editable, |d| {
                        d.child(
                            super::editing::edit_button(SharedString::from(format!("pr-thread-edit-{cid}")), group.clone(), t("Edit comment"), cx)
                                .on_click(cx.listener(move |this, _, window, cx| this.edit_comment(&cid, "review-comment", &body, window, cx))),
                        )
                    })
                    .into_any_element()
            }
        };
        v_flex()
            .id(group.clone())
            .group(group.clone())
            .min_w_0()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(parts::actor_label(format!("pr-thread-author-{}", comment.id), comment.author.as_ref(), None, false, window, cx))
                    .child(div().child(crate::ui::pages::ago(&comment.created_at)))
                    .children(reactions.map(|r| r.ml_auto().justify_end())),
            )
            .child(body)
            .into_any_element()
    }

    /// The reply box under a conversation, or its Reply button.
    fn render_reply(&mut self, thread_id: &str, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.replying.as_ref().filter(|(id, _, _)| id == thread_id) {
            Some((_, field, _)) => {
                let empty = field.read(cx).value(cx).trim().is_empty();
                let pending = self.reply_pending;
                v_flex()
                    .mt_2()
                    .child(field.clone())
                    .child(
                        h_flex()
                            .mt_2()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .child(
                                parts::xs_button("pr-reply-cancel", None, t_jsx("Cancel"), Variant::Ghost, true, cx)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.replying = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                parts::xs_button("pr-reply-send", None, t_jsx_ctx("Reply", "verb, button"), Variant::Primary, !pending && !empty, cx)
                                    .when(!pending && !empty, |b| b.on_click(cx.listener(|this, _, window, cx| this.send_reply(window, cx)))),
                            ),
                    )
                    .into_any_element()
            }
            None => {
                let id = thread_id.to_owned();
                h_flex()
                    .mt_2()
                    .child(
                        parts::xs_button(SharedString::from(format!("pr-reply-{id}")), None, t_jsx_ctx("Reply", "verb, button"), Variant::Ghost, true, cx)
                            .on_click(cx.listener(move |this, _, window, cx| this.open_reply(&id, window, cx))),
                    )
                    .into_any_element()
            }
        }
    }

    fn open_reply(&mut self, thread_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let scope = textarea::scope_for(&detail.project_id, logic::completion_support(&detail));
        let (field, subscription) = textarea::make((2, 8), t_ctx("Reply", "noun, placeholder"), scope, Frame::Small, window, cx, |this: &mut Self, event, window, cx| match event {
            TextareaEvent::Change => cx.notify(),
            TextareaEvent::Submit => this.send_reply(window, cx),
            TextareaEvent::Cancel => {
                this.replying = None;
                cx.notify();
            }
        });
        field.update(cx, |field, cx| field.focus(window, cx));
        self.replying = Some((thread_id.to_owned(), field, subscription));
        cx.notify();
    }

    /// `pullRequests.replyToThread`.
    fn send_reply(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some((thread_id, field, _)) = self.replying.as_ref() else { return };
        let body = field.read(cx).value(cx).trim().to_owned();
        if body.is_empty() || self.reply_pending {
            return;
        }
        self.reply_pending = true;
        let thread_id = thread_id.clone();
        let view = cx.entity().downgrade();
        super::store::call(
            "pullRequests.replyToThread",
            self.reference.with(json!({"threadId": thread_id, "body": body})),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.reply_pending = false;
                    match result {
                        Ok(_) => {
                            this.replying = None;
                            this.refresh(cx);
                        }
                        Err(error) => {
                            this.stores.show_toast(Toast::error(t("Reply could not be posted")).error_description(error), cx);
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    /// `pullRequests.threadComments`: the next page of a long conversation.
    fn load_more_replies(&mut self, thread_id: &str, cursor: &str, cx: &mut Context<Self>) {
        if !self.loading_more.insert(thread_id.to_owned()) {
            return;
        }
        let tid = thread_id.to_owned();
        let view = cx.entity().downgrade();
        super::store::call(
            "pullRequests.threadComments",
            self.reference.with(json!({"threadId": thread_id, "cursor": cursor})),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.loading_more.remove(&tid);
                    match result {
                        Ok(value) => {
                            let page: Vec<ThreadComment> = crate::model::decode_list(value.get("comments"));
                            let next = value.get("nextCursor").and_then(Value::as_str).map(str::to_owned);
                            let entry = this.thread_pages.entry(tid).or_insert_with(|| (Vec::new(), None));
                            for comment in page {
                                if !entry.0.iter().any(|c| c.id == comment.id) {
                                    entry.0.push(comment);
                                }
                            }
                            entry.1 = next;
                        }
                        Err(error) => {
                            this.stores.show_toast(Toast::error(t("More comments could not be loaded")).error_description(error), cx);
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    /// `PullRequestResolveThreadButton`: resolves or reopens a conversation.
    pub(super) fn set_thread_resolved(&mut self, thread_id: &str, resolved: bool, cx: &mut Context<Self>) {
        if !self.resolving.insert(thread_id.to_owned()) {
            return;
        }
        let tid = thread_id.to_owned();
        let view = cx.entity().downgrade();
        super::store::call(
            "pullRequests.setThreadResolution",
            self.reference.with(json!({"threadId": thread_id, "resolved": resolved})),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.resolving.remove(&tid);
                    match result {
                        Ok(_) => this.refresh_activity(cx),
                        Err(_) => {
                            this.stores.show_toast(Toast::error(t("The conversation could not be updated")), cx);
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    /// Opens the editor on one comment (`CommentEditing.onEdit`).
    pub(super) fn edit_comment(&mut self, id: &str, kind: &str, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let scope = textarea::scope_for(&detail.project_id, logic::completion_support(&detail));
        let editor = cx.new(|cx| MarkdownEditor::new(format!("pr-edit-{id}"), body, None, scope, false, window, cx));
        let (cid, kind) = (id.to_owned(), kind.to_owned());
        let subscription = cx.subscribe(&editor, move |this, editor, event: &EditorEvent, cx| match event {
            EditorEvent::Cancel => {
                this.comment_editor = None;
                cx.notify();
            }
            EditorEvent::Save(body) => this.save_comment(&cid, &kind, body.clone(), editor, cx),
        });
        self.comment_editor = Some((id.to_owned(), editor, subscription));
        cx.notify();
    }

    /// `pullRequests.updateComment`; review summaries cannot be rewritten.
    fn save_comment(&mut self, id: &str, kind: &str, body: String, editor: Entity<MarkdownEditor>, cx: &mut Context<Self>) {
        if kind == "review" {
            return;
        }
        editor.update(cx, |editor, cx| editor.set_saving(true, cx));
        let view = cx.entity().downgrade();
        let cid = id.to_owned();
        super::store::call(
            "pullRequests.updateComment",
            self.reference.with(json!({"commentId": id, "kind": kind, "body": body})),
            move |result, cx| {
                editor.update(cx, |editor, cx| editor.set_saving(false, cx));
                let _ = view.update(cx, |this, cx| {
                    match result {
                        Ok(_) => {
                            if this.comment_editor.as_ref().is_some_and(|(id, _, _)| *id == cid) {
                                this.comment_editor = None;
                            }
                            for (comments, _) in this.thread_pages.values_mut() {
                                if let Some(comment) = comments.iter_mut().find(|c| c.id == cid) {
                                    comment.body = body.clone();
                                }
                            }
                            this.refresh_activity(cx);
                        }
                        Err(_) => {
                            this.stores.show_toast(Toast::error(t("The comment could not be saved")), cx);
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        );
    }
}
