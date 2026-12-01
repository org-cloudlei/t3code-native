//! Comments on a file's lines (`EditableFileSurface`'s `lineAnnotations`, Pierre's line
//! selection and gutter utility, `DiffCommentAnnotation`). A press on a line number selects it
//! and dragging extends the selection; the gutter's "+" does the same from the selected lines.
//! Releasing opens a draft under the last line, and a comment joins the composer as a chip.
//! The drafts and comments sit in block gaps the editor leaves under their line, so the code
//! below moves down to make room, as Pierre's annotation rows push it.

use super::FilesView;
use crate::i18n::t_jsx;
use crate::model::line_comments::{self as logic, CommentKind, FileComment, LineSelection};
use crate::state::Route;
use crate::ui::composer::ComposerView;
use crate::ui::dialog::Variant;
use crate::ui::pull_request::parts;
use crate::ui::pull_request::textarea::{self, CompletingTextarea, Frame, TextareaEvent};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::input::{EditorState, RopeExt};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;

/// Pierre's gutter utility: a line-high square in `--diffs-modified-base`.
const UTILITY: f32 = 20.;

/// One file's comment state.
#[derive(Default)]
pub(super) struct Comments {
    comments: Vec<FileComment>,
    selection: LineSelection<u32>,
    hovered: Option<u32>,
    draft: Option<(String, Entity<CompletingTextarea>, Subscription)>,
    /// The text the annotations were placed against, which edits remap them from.
    text: String,
}

impl Comments {
    fn has_draft(&self) -> bool {
        self.comments.iter().any(|c| c.kind == CommentKind::Draft)
    }
}

/// The top and bottom of a one-based line, in window coordinates, while it is laid out.
fn line_span(state: &EditorState, line: u32) -> Option<(Pixels, Pixels)> {
    let row = line.checked_sub(1)? as usize;
    let text = state.text();
    if row >= text.lines_len() {
        return None;
    }
    let start = text.line_start_offset(row);
    let bounds = state.range_to_bounds(&(start..start + text.line_len(row)))?;
    Some((bounds.top(), bounds.bottom()))
}

/// The laid-out line at `y`, one-based: the one under it, else the nearest above or below.
/// An annotation's gap is no line.
fn line_at(state: &EditorState, y: Pixels) -> Option<u32> {
    if state.block_gap_bounds().iter().any(|(_, gap)| gap.top() <= y && y < gap.bottom()) {
        return None;
    }
    // The last layout's visible range counts buffer lines.
    let lines = state.visible_row_range()?;
    let mut last = None;
    for line in lines.start as u32 + 1..=lines.end as u32 {
        let Some((top, bottom)) = line_span(state, line) else { continue };
        if y < top {
            return last.or(Some(line));
        }
        if y < bottom {
            return Some(line);
        }
        last = Some(line);
    }
    last
}

/// Pierre's annotation row: `--diffs-bg-context` behind the annotation and
/// `--diffs-bg-context-gutter` beside it in the number column, both mixed from the code
/// background toward `--diffs-mixer`.
fn annotation_fills(cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    let (mixer, context, gutter) = if theme.is_dark() { (white(), 0.075, 0.45) } else { (black(), 0.015, 0.9) };
    (theme.background.blend(mixer.opacity(context)), theme.background.blend(mixer.opacity(context * gutter)))
}

/// The editor with an annotation row in a block gap under each of its lines. Each frame the
/// rows are measured, their heights reserved, the editor laid out around them, and the rows
/// placed where it put the gaps, so they move with the code instead of trailing it. The
/// selected lines' tint and the gutter's "+" are placed from that same layout.
struct Annotated {
    editor: Entity<EditorState>,
    child: AnyElement,
    /// Zero-based buffer lines and the annotation rows under them.
    rows: Vec<(usize, AnyElement)>,
    /// The row's fill, and its gutter cell's.
    fills: (Hsla, Hsla),
    /// The rows in view: each one's index, its whole width, and its gutter cell.
    placed: Vec<(usize, Bounds<Pixels>, Bounds<Pixels>)>,
    /// The selected one-based lines, with the code's and the number column's tint.
    selection: Option<((u32, u32), (Hsla, Hsla))>,
    /// Each selected line's whole width and its number cell, as laid out this frame.
    tints: Vec<(Bounds<Pixels>, Bounds<Pixels>)>,
    /// The number column's press target, over the editor and under the utility.
    strip: AnyElement,
    /// The gutter utility on the hovered one-based line.
    utility: Option<(u32, AnyElement)>,
    utility_placed: bool,
}

impl Annotated {
    /// The left of the code column and the right of the text, for the editor's last layout.
    fn column(state: &EditorState) -> (Pixels, Pixels) {
        let text = state.input_bounds();
        let gutter = state.text_origin_offset().unwrap_or_default();
        (text.left() + (gutter - px(super::editor::TEXT_INSET)).max(px(0.)), text.right())
    }
}

impl Element for Annotated {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let (left, right) = Self::column(self.editor.read(cx));
        let width = AvailableSpace::Definite((right - left).max(px(0.)));
        let heights: Vec<(usize, Pixels)> = self
            .rows
            .iter_mut()
            .map(|(line, row)| (*line, row.layout_as_root(size(width, AvailableSpace::MinContent), window, cx).height))
            .collect();
        self.editor.update(cx, |state, cx| state.set_block_gaps(heights, cx));
        self.child.prepaint(window, cx);
        let state = self.editor.read(cx);
        let (left, _) = Self::column(state);
        let gaps = state.block_gap_bounds().to_vec();
        let gutter = state.text_origin_offset().unwrap_or(px(0.));
        if let Some(((start, end), _)) = self.selection {
            for line in start..=end {
                let Some((top, bottom)) = line_span(state, line) else { continue };
                let row = Bounds::from_corners(point(bounds.left(), top), point(bounds.right(), bottom));
                let number = Bounds::from_corners(row.origin, point(bounds.left() + gutter, bottom));
                self.tints.push((row, number));
            }
        }
        let utility_top = self.utility.as_ref().and_then(|(line, _)| line_span(state, *line)).map(|(top, _)| top);
        self.strip.prepaint_as_root(bounds.origin, size(px(f32::from(gutter)), bounds.size.height).map(AvailableSpace::Definite), window, cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (line, gap) in gaps {
                let Some(ix) = self.rows.iter().position(|(row_line, _)| *row_line == line) else { continue };
                self.rows[ix].1.prepaint_at(point(left, gap.top()), window, cx);
                let row = Bounds::from_corners(point(bounds.left(), gap.top()), point(bounds.right(), gap.bottom()));
                let gutter = Bounds::from_corners(row.origin, point(left, gap.bottom()));
                self.placed.push((ix, row, gutter));
            }
            if let (Some((_, utility)), Some(top)) = (self.utility.as_mut(), utility_top) {
                let x = bounds.left() + (gutter - px(UTILITY - 4.)).max(px(0.));
                utility.prepaint_as_root(point(x, top), size(px(UTILITY), px(UTILITY)).map(AvailableSpace::Definite), window, cx);
                self.utility_placed = true;
            }
        });
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let (fill_color, gutter_color) = self.fills;
        let tint = self.selection.map(|(_, tint)| tint);
        // Under the editor, so its scrollbar stays over the row's right edge.
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some((code, _)) = tint {
                for (row, _) in &self.tints {
                    window.paint_quad(fill(*row, code));
                }
            }
            for (_, row, _) in &self.placed {
                window.paint_quad(fill(*row, fill_color));
            }
        });
        self.child.paint(window, cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (ix, _, gutter) in &self.placed {
                window.paint_quad(fill(*gutter, gutter_color));
                self.rows[*ix].1.paint(window, cx);
            }
            if let Some((_, number)) = tint {
                for (_, cell) in &self.tints {
                    window.paint_quad(fill(*cell, number));
                }
            }
        });
        self.strip.paint(window, cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some((_, utility)) = self.utility.as_mut().filter(|_| self.utility_placed) {
                utility.paint(window, cx);
            }
        });
    }
}

/// `light-dark(color-mix(in lab, bg N%, var(--diffs-selection-base)))`: Pierre's selected line,
/// its number column a step stronger.
fn selection_fill(dark: bool, gutter: bool, cx: &App) -> Hsla {
    let amount = match (dark, gutter) {
        (false, false) => 0.18,
        (true, false) => 0.25,
        (false, true) => 0.25,
        (true, true) => 0.4,
    };
    crate::ui::diff::modified_base(cx).opacity(amount)
}

impl FilesView {
    fn composer_route(&self, cx: &App) -> Route {
        self.stores.nav.read(cx).view().clone()
    }

    /// Re-renders while comments show, so a chip removed from the composer takes its comment.
    fn watch_composer(&mut self, cx: &mut Context<Self>) {
        let showing = self.comments.values().any(|c| !c.comments.is_empty());
        if !showing {
            self.composer_watch = None;
        } else if self.composer_watch.is_none()
            && let Some(composer) = ComposerView::main(cx)
        {
            self.composer_watch = Some(cx.observe(&composer, |_, _, cx| cx.notify()));
        }
    }

    fn prompt_ids(&self, comments: &[FileComment], cx: &App) -> HashSet<String> {
        let route = self.composer_route(cx);
        ComposerView::main(cx).map_or_else(HashSet::new, |composer| {
            composer.read(cx).review_comment_ids(&route, comments.iter().map(|c| c.id.as_str()), cx)
        })
    }

    /// `handleEditChange`: annotations follow their lines, and the chips of those still in the
    /// prompt take the new range and text.
    pub(super) fn remap_comments(&mut self, path: &str, contents: &str, cx: &mut Context<Self>) {
        let Some(state) = self.comments.get_mut(path) else { return };
        let old = std::mem::replace(&mut state.text, contents.to_owned());
        if state.comments.is_empty() {
            return;
        }
        let Some(moved) = logic::remap(&state.comments, &old, contents) else { return };
        state.comments = moved;
        let comments = state.comments.clone();
        let in_prompt = self.prompt_ids(&comments, cx);
        let route = self.composer_route(cx);
        let Some(composer) = ComposerView::main(cx) else { return };
        for comment in comments.iter().filter(|c| c.kind == CommentKind::Comment && in_prompt.contains(&c.id)) {
            let context = logic::file_review_comment(&comment.id, path, comment.start, comment.end, &comment.text, contents);
            composer.update(cx, |composer, cx| composer.refresh_review_comment(&route, &context, cx));
        }
    }

    /// `beginComment`: a draft on the selected lines, focused, the editor's selection cleared.
    fn begin_comment(&mut self, path: &str, start: u32, end: u32, editor: &Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) {
        editor.update(cx, |state, cx| {
            let caret = state.cursor();
            state.set_selected_range(caret..caret, cx);
        });
        let text = editor.read(cx).value().to_string();
        let owner = path.to_owned();
        let (field, subscription) = textarea::make(
            (2, 8),
            crate::i18n::t("Add a comment…"),
            None,
            Frame::Small,
            window,
            cx,
            move |this: &mut Self, event, window, cx| match event {
                TextareaEvent::Change => cx.notify(),
                TextareaEvent::Submit => this.submit_comment(&owner, window, cx),
                TextareaEvent::Cancel => this.remove_comment(&owner, None, window, cx),
            },
        );
        field.update(cx, |field, cx| field.focus(window, cx));
        let state = self.comments.entry(path.to_owned()).or_default();
        if state.text.is_empty() {
            state.text = text;
        }
        let id = logic::begin(&mut state.comments, start, end);
        state.draft = Some((id, field, subscription));
        self.watch_composer(cx);
        cx.notify();
    }

    /// `submitAnnotationEntry`: the draft becomes a comment and its chip goes to the composer.
    fn submit_comment(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.comments.get_mut(path) else { return };
        let Some((id, field, _)) = state.draft.as_ref() else { return };
        let body = field.read(cx).value(cx).trim().to_owned();
        if body.is_empty() {
            return;
        }
        let id = id.clone();
        state.draft = None;
        state.selection.clear();
        let Some(comment) = state.comments.iter_mut().find(|c| c.id == id) else { return };
        comment.kind = CommentKind::Comment;
        comment.text = body.clone();
        let (start, end) = (comment.start, comment.end);
        let contents = state.text.clone();
        let context = logic::file_review_comment(&id, path, start, end, &body, &contents);
        let route = self.composer_route(cx);
        if let Some(composer) = ComposerView::main(cx) {
            composer.update(cx, |composer, cx| composer.add_review_comment(&route, &context, window, cx));
        }
        cx.notify();
    }

    /// `removeAnnotationEntry`: the draft (`None`) or a comment goes, with its chip.
    fn remove_comment(&mut self, path: &str, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.comments.get_mut(path) else { return };
        let id = match id {
            Some(id) => id,
            None => match state.draft.take() {
                Some((id, _, _)) => id,
                None => return,
            },
        };
        if state.draft.as_ref().is_some_and(|(draft, _, _)| *draft == id) {
            state.draft = None;
        }
        state.selection.clear();
        state.comments.retain(|c| c.id != id);
        let route = self.composer_route(cx);
        if let Some(composer) = ComposerView::main(cx) {
            composer.update(cx, |composer, cx| composer.remove_review_comment(&route, &id, window, cx));
        }
        self.watch_composer(cx);
        cx.notify();
    }

    /// The editor with its gutter's line selection, the selected lines' tint and the drafts
    /// and comments under their lines.
    pub(super) fn render_commentable_editor(&mut self, path: &str, editor: &Entity<EditorState>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let (selection, hovered, blocked, comments) = match self.comments.get(path) {
            Some(c) => (c.selection.ordered(), c.hovered, c.has_draft(), c.comments.clone()),
            None => (None, None, false, Vec::new()),
        };
        let in_prompt = self.prompt_ids(&comments, cx);
        let shown: Vec<FileComment> = logic::prompt_entries(&comments, &in_prompt).into_iter().cloned().collect();
        let selection = selection.map(|range| (range, (selection_fill(dark, false, cx), selection_fill(dark, true, cx))));
        let utility = hovered.filter(|_| !blocked).map(|line| {
            let view = cx.entity().downgrade();
            let owner = path.to_owned();
            (
                line,
                div()
                    .id("file-line-comment")
                    .size(px(UTILITY))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .bg(crate::ui::diff::modified_base(cx))
                    .text_color(theme.background)
                    .child(lucide(Lucide::Plus).size(px(14.)))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = view.update(cx, |this, cx| {
                            let state = this.comments.entry(owner.clone()).or_default();
                            state.selection.press_utility(line);
                            cx.notify();
                        });
                    })
                    .into_any_element(),
            )
        });
        let mut by_line: Vec<(u32, Vec<&FileComment>)> = Vec::new();
        for comment in &shown {
            match by_line.iter_mut().find(|(line, _)| *line == comment.end) {
                Some((_, group)) => group.push(comment),
                None => by_line.push((comment.end, vec![comment])),
            }
        }
        let fills = annotation_fills(cx);
        let mut rows = Vec::new();
        for (line, group) in by_line {
            let Some(row) = (line as usize).checked_sub(1) else { continue };
            let entries: Vec<AnyElement> = group.into_iter().map(|c| self.render_annotation(path, c, cx)).collect();
            // `renderAnnotation`'s `py-1` wrapper in Pierre's annotation row.
            let element = v_flex()
                .id(SharedString::from(format!("file-annotation-{line}")))
                .occlude()
                .w_full()
                .py_1()
                .bg(fills.0)
                .children(entries)
                .into_any_element();
            rows.push((row, element));
        }
        let strip = {
            let view = cx.entity().downgrade();
            let editor = editor.downgrade();
            let owner = path.to_owned();
            div().size_full().on_mouse_down(MouseButton::Left, move |event, _, cx| {
                let (Some(view), Some(editor)) = (view.upgrade(), editor.upgrade()) else { return };
                let Some(line) = line_at(editor.read(cx), event.position.y) else { return };
                let blocked = view.read(cx).comments.get(&owner).is_some_and(Comments::has_draft);
                if blocked {
                    return;
                }
                cx.stop_propagation();
                view.update(cx, |this, cx| {
                    let state = this.comments.entry(owner.clone()).or_default();
                    state.selection.press_number(line, event.modifiers.shift);
                    cx.notify();
                });
            })
        };
        let moved = {
            let editor = editor.downgrade();
            let owner = path.to_owned();
            cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some(editor) = editor.upgrade() else { return };
                let line = line_at(editor.read(cx), event.position.y);
                let state = this.comments.entry(owner.clone()).or_default();
                let mut changed = state.hovered != line;
                state.hovered = line;
                if let Some(line) = line.filter(|_| state.selection.active()) {
                    changed |= state.selection.drag(line);
                }
                if changed {
                    cx.notify();
                }
            })
        };
        let released = {
            let editor = editor.clone();
            let owner = path.to_owned();
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                let Some(state) = this.comments.get_mut(&owner) else { return };
                if !state.selection.active() {
                    return;
                }
                match state.selection.release() {
                    Some((start, end)) => this.begin_comment(&owner, start, end, &editor, window, cx),
                    None => cx.notify(),
                }
            }
        };
        let released = std::rc::Rc::new(released);
        let pressed = {
            let owner = path.to_owned();
            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                // `installFileEditorDismissal`: a press in the text clears selected lines.
                if let Some(state) = this.comments.get_mut(&owner)
                    && !state.has_draft()
                    && state.selection.range.is_some()
                    && !state.selection.active()
                {
                    state.selection.clear();
                    cx.notify();
                }
            })
        };
        let left = path.to_owned();
        div()
            .id("file-commentable")
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .on_mouse_move(moved)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !*hovered && let Some(state) = this.comments.get_mut(&left) {
                    state.hovered = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, pressed)
            .on_mouse_up(MouseButton::Left, {
                let released = released.clone();
                cx.listener(move |this, _, window, cx| (released.as_ref())(this, window, cx))
            })
            .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _, window, cx| (released.as_ref())(this, window, cx)))
            .child(Annotated {
                editor: editor.clone(),
                child: super::editor::render(editor, cx),
                rows,
                fills,
                placed: Vec::new(),
                selection,
                tints: Vec::new(),
                strip: strip.into_any_element(),
                utility,
                utility_placed: false,
            })
            .into_any_element()
    }

    /// `DiffCommentAnnotation`: the draft's field and buttons, or a comment with its delete.
    fn render_annotation(&self, path: &str, comment: &FileComment, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let range = logic::range_label(comment.start, comment.end);
        if comment.kind == CommentKind::Draft {
            let Some((_, field, _)) = self.comments.get(path).and_then(|c| c.draft.as_ref()) else {
                return div().into_any_element();
            };
            let empty = field.read(cx).value(cx).trim().is_empty();
            let (cancel_path, submit_path) = (path.to_owned(), path.to_owned());
            return v_flex()
                .px_3()
                .py_2()
                .debug_selector(move || format!("Comment on lines {range}"))
                .child(field.clone())
                .child(
                    h_flex()
                        .mt(px(6.))
                        .flex_wrap()
                        .gap_1()
                        .child(div().mr_auto().text_size(px(9.)).text_color(theme.muted_foreground.opacity(0.7)).child(t_jsx("⌘/Ctrl Enter to send")))
                        .child(
                            parts::xs_button("file-comment-cancel", None, t_jsx("Cancel"), Variant::GhostMuted, true, cx)
                                .on_click(cx.listener(move |this, _, window, cx| this.remove_comment(&cancel_path, None, window, cx))),
                        )
                        .child(
                            parts::xs_button("file-comment-submit", None, crate::i18n::t_ctx("Comment", "verb, submit button"), Variant::Primary, !empty, cx)
                                .when(!empty, |b| b.on_click(cx.listener(move |this, _, window, cx| this.submit_comment(&submit_path, window, cx)))),
                        ),
                )
                .into_any_element();
        }
        let group = SharedString::from(format!("file-comment-{}", comment.id));
        let (id, owner) = (comment.id.clone(), path.to_owned());
        let primary = theme.primary;
        h_flex()
            .id(SharedString::from(format!("file-comment-card-{}", comment.id)))
            .group(group.clone())
            .min_w_0()
            .items_start()
            .gap(px(10.))
            .border_l_2()
            .border_color(primary.opacity(0.55))
            .bg(primary.opacity(0.045))
            .px_3()
            .py(px(10.))
            .text_color(theme.foreground)
            .child(div().h(px(20.)).flex().items_center().flex_none().child(svg().path("icons/message-circle.svg").size(px(14.)).text_color(primary.opacity(0.7))))
            .child(div().min_w_0().flex_1().tw_sm().whitespace_normal().child(comment.text.clone()))
            .child(
                div().id(SharedString::from(format!("file-comment-delete-slot-{}", comment.id))).flex_none().my(px(-4.)).mr(px(-4.)).invisible().group_hover(group, |d| d.visible()).child(
                    parts::icon_xs_path(SharedString::from(format!("file-comment-delete-{}", comment.id)), "icons/trash-2.svg", Variant::GhostMuted, cx)
                        .on_click(cx.listener(move |this, _, window, cx| this.remove_comment(&owner, Some(id.clone()), window, cx))),
                ),
            )
            .into_any_element()
    }
}
