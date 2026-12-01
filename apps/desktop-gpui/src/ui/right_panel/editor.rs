//! The editable file surface (`EditableFileSurface`, Pierre's `File` with `edit` on) on
//! gpui-base's code editor, painted with the Pierre palette the read-only viewer and the
//! markdown fences use, and `fileSaveSessions`' writes: each edit marks the file pending and
//! writes it through `projects.writeFile` after 500ms, a write at a time and the newest last.

use crate::ui::markdown::syntax;
use gpui_kit::base::input::{
    DiagnosticColors, Editor, EditorState, FoldRange, HighlightStyleResolver, InputEdit,
    InputEditorStyle, InputHighlighter, InputHighlighterFactory, Position, Rope, WrappingIndent,
};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::GutterStyle;
use gpui_kit::*;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// `createFileSaveSessions({ debounceMs: 500 })`.
pub const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);
/// The viewer's code size and 20px rows.
const CODE_SIZE: f32 = 13.;
const CODE_LINE: f32 = 20.;
/// How far the text sits inside the code column, right of the gutter (Pierre's line padding).
pub const TEXT_INSET: f32 = 8.;

/// The language a file's extension names, as the read-only viewer asks for it.
pub fn language(path: &str) -> SharedString {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map_or(name, |(_, extension)| extension)
        .to_ascii_lowercase()
        .into()
}

/// gpui-component's tree-sitter highlighter behind the editor's seam, parsing each edit
/// incrementally; Pierre's files have no folding.
struct Highlighter {
    inner: SyntaxHighlighter,
}

fn tree_sitter_edit(edit: InputEdit) -> tree_sitter::InputEdit {
    tree_sitter::InputEdit {
        start_byte: edit.start_byte,
        old_end_byte: edit.old_end_byte,
        new_end_byte: edit.new_end_byte,
        start_position: tree_sitter::Point::new(edit.start_position.row, edit.start_position.column),
        old_end_position: tree_sitter::Point::new(
            edit.old_end_position.row,
            edit.old_end_position.column,
        ),
        new_end_position: tree_sitter::Point::new(
            edit.new_end_position.row,
            edit.new_end_position.column,
        ),
    }
}

impl InputHighlighter for Highlighter {
    fn language(&self) -> SharedString {
        self.inner.language().clone()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        self.inner.update(edit.map(tree_sitter_edit), text, None);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        self.inner.styles(range, resolver)
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

fn highlighter_factory() -> InputHighlighterFactory {
    Rc::new(|language| {
        Some(Box::new(Highlighter {
            inner: SyntaxHighlighter::new(language),
        }) as Box<dyn InputHighlighter>)
    })
}

/// The viewer's colors: Pierre's code foreground, its line selection tint for the active line.
fn style(cx: &App) -> InputEditorStyle {
    let theme = cx.theme();
    let dark = theme.is_dark();
    InputEditorStyle {
        foreground: syntax::foreground(dark),
        muted_foreground: theme.muted_foreground,
        background: theme.background,
        border: theme.border,
        selection: theme.selection,
        caret: theme.caret,
        diagnostics: DiagnosticColors::default(),
        highlight_styles: syntax::resolver(dark),
        editor_invisible: None,
        editor_active_line: Some(theme.primary.opacity(if dark { 0.16 } else { 0.09 })),
        editor_gutter_background: None,
        fold_icon_renderer: None,
    }
}

fn gutter(cx: &App) -> GutterStyle {
    let theme = cx.theme();
    GutterStyle::default()
        .with_gap(px(17.))
        .with_line_number_color(theme.muted_foreground)
        .with_active_line_number_color(theme.foreground)
}

/// A file's editor holding `contents`.
pub fn new_editor(
    path: &str,
    contents: &str,
    wrap: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let language = language(path);
    let contents = contents.to_owned();
    let style = style(cx);
    cx.new(|cx| {
        let mut state = EditorState::new(window, cx)
            .line_number(true)
            .folding(false)
            .indent_guides(false)
            .searchable(false)
            .soft_wrap(wrap)
            // `white-space: pre-wrap`: a wrapped line goes on at the text's left edge.
            .wrapping_indent(WrappingIndent::None)
            .language(language)
            .default_value(contents);
        state.set_highlighter_factory(highlighter_factory(), cx);
        state.set_editor_style(style);
        // The read-only viewer's gutter: numbers end 9px before its edge, text 8px after it.
        state.set_editor_paddings(Edges {
            top: px(8.),
            right: px(12.),
            bottom: px(8.),
            left: px(1.),
        });
        state
    })
}

/// The editor element, at the viewer's code size and line height.
pub fn render(state: &Entity<EditorState>, cx: &mut App) -> AnyElement {
    let style = style(cx);
    state.update(cx, |state, _| state.set_editor_style(style));
    let mono = cx.theme().mono_font_family.clone();
    div()
        .id("file-editor")
        .debug_selector(|| "File contents".into())
        .size_full()
        .min_h_0()
        .font_family(mono)
        .text_size(px(CODE_SIZE))
        .line_height(px(CODE_LINE))
        .child(Editor::new(state).with_line_number_renderer(gutter(cx)))
        .into_any_element()
}

/// Puts the caret on a one-based line and brings it into view (`revealLine`).
pub fn reveal(state: &Entity<EditorState>, line: u32, window: &mut Window, cx: &mut App) {
    state.update(cx, |state, cx| {
        let row = line.saturating_sub(1);
        state.set_cursor_position(
            Position {
                line: row,
                character: 0,
            },
            window,
            cx,
        );
    });
}

/// Replaces the editor's text with contents changed outside it, keeping the caret and the
/// scroll position where they were (`setExternalFile`).
pub fn replace(state: &Entity<EditorState>, contents: &str, window: &mut Window, cx: &mut App) {
    state.update(cx, |state, cx| {
        let cursor = state.cursor_position();
        let scroll = state.scroll_y_f64();
        state.set_value(contents.to_owned(), window, cx);
        state.set_cursor_position(cursor, window, cx);
        state.set_scroll_y_f64(scroll, cx);
    });
}

/// One file's write queue (`FileSaveCoordinator`).
#[derive(Default)]
pub struct Save {
    pub latest: String,
    latest_revision: u64,
    confirmed_revision: u64,
    saving: bool,
    flushing: bool,
    last_change: Option<Instant>,
    pub timer: Option<Task<()>>,
}

/// What a write pass should do next.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// Nothing is left to write.
    Settled,
    /// Write these contents, then report `revision`.
    Write(String, u64),
    /// A write is already in flight; it picks up the rest when it lands.
    Busy,
}

impl Save {
    /// `change`: the newest contents, written after the debounce.
    pub fn change(&mut self, contents: String) {
        self.latest = contents;
        self.latest_revision += 1;
        self.last_change = Some(Instant::now());
    }

    /// `unconfirmedContents !== null`: edits not written yet.
    pub fn pending(&self) -> bool {
        self.latest_revision != self.confirmed_revision
    }

    /// `persistLatest`'s start.
    pub fn begin(&mut self) -> Next {
        if self.saving {
            return Next::Busy;
        }
        if !self.pending() {
            self.flushing = false;
            return Next::Settled;
        }
        self.saving = true;
        Next::Write(self.latest.clone(), self.latest_revision)
    }

    /// `persistLatest`'s end: whether the newest edit is written, and how long to wait before
    /// writing what came in meanwhile (no wait while flushing).
    pub fn finish(&mut self, revision: u64, ok: bool) -> Option<Duration> {
        self.saving = false;
        if ok {
            self.confirmed_revision = self.confirmed_revision.max(revision);
        }
        if !self.pending() || (!ok && revision == self.latest_revision) {
            self.flushing = false;
            return None;
        }
        if self.flushing {
            return Some(Duration::ZERO);
        }
        let since = self.last_change.map_or(SAVE_DEBOUNCE, |at| at.elapsed());
        Some(SAVE_DEBOUNCE.saturating_sub(since))
    }

    /// `flush`: write now instead of after the debounce.
    pub fn flush(&mut self) {
        self.timer = None;
        self.flushing = true;
    }
}

#[cfg(test)]
mod tests {
    use super::{Next, Save, language};
    use std::time::Duration;

    #[test]
    fn languages_come_from_the_extension() {
        assert_eq!(language("src/App.TSX").as_ref(), "tsx");
        assert_eq!(language("Makefile").as_ref(), "makefile");
    }

    #[test]
    fn writes_go_one_at_a_time_and_the_newest_wins() {
        let mut save = Save::default();
        assert_eq!(save.begin(), Next::Settled);
        save.change("a".into());
        assert!(save.pending());
        assert_eq!(save.begin(), Next::Write("a".into(), 1));
        // Typing while the write is in flight queues behind it.
        save.change("ab".into());
        assert_eq!(save.begin(), Next::Busy);
        let wait = save.finish(1, true);
        assert!(wait.is_some_and(|w| w <= Duration::from_millis(500)));
        assert!(save.pending());
        assert_eq!(save.begin(), Next::Write("ab".into(), 2));
        assert_eq!(save.finish(2, true), None);
        assert!(!save.pending());
    }

    #[test]
    fn a_failed_write_keeps_the_edit_pending_and_a_flush_retries_at_once() {
        let mut save = Save::default();
        save.change("x".into());
        assert_eq!(save.begin(), Next::Write("x".into(), 1));
        assert_eq!(save.finish(1, false), None);
        assert!(save.pending());
        save.flush();
        save.change("xy".into());
        assert_eq!(save.begin(), Next::Write("xy".into(), 2));
        save.change("xyz".into());
        assert_eq!(save.finish(2, true), Some(Duration::ZERO));
    }
}
