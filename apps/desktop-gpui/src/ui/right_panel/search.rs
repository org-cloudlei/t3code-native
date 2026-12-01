//! The palette's two file searches (`CommandPalette`'s `files` and `content` modes):
//! `files/ProjectFilePicker.tsx` ("Search files…", `projects.searchEntries`) and
//! `search/ProjectContentSearchDialog.tsx` ("Search in <project>", `projects.searchContents`).
//! Both open in the command palette's place and open their pick as a file tab.

use crate::i18n::t_jsx;
use super::surfaces::SurfaceContext;
use crate::i18n::{number, t, t_ctx, t_with};
use crate::state::Stores;
use crate::theme;
use crate::ui::markdown::syntax;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::input::{MoveDown, MoveUp};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

/// `PROJECT_PATH_SEARCH_DEBOUNCE_MS` and `PROJECT_CONTENT_SEARCH_DEBOUNCE_MS`.
const DEBOUNCE: Duration = Duration::from_millis(120);
/// `PROJECT_FILE_PICKER_RESULT_LIMIT`, `PROJECT_CONTENT_SEARCH_LIMIT`.
const FILE_LIMIT: usize = 200;
const CONTENT_LIMIT: usize = 500;
/// `PROJECT_SEARCH_CONTENTS_QUERY_MAX_LENGTH`.
const CONTENT_QUERY_MAX: usize = 256;
const INPUT_ROW: f32 = 48.;
const FOOTER: f32 = 41.;
/// The content dialog's `h-105`, and `tall-list`'s `max-h-[min(34rem,76vh)]`.
const CONTENT_HEIGHT: f32 = 420.;
const TALL_LIST: f32 = 544.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Files,
    Content,
}

/// What Escape does: close, or go back to the palette the search opened from.
pub type Back = Rc<dyn Fn(&mut Window, &mut App)>;

/// A file picker row (`ProjectFilePickerMatch`).
#[derive(Clone, Debug, PartialEq)]
pub struct FileMatch {
    pub path: String,
    pub name: String,
    pub name_indices: Vec<usize>,
    pub path_indices: Vec<usize>,
}

/// `findMatchIndices`: the byte offsets of each query character found in order, or none.
fn match_indices(value: &str, query: &[char]) -> Option<Vec<usize>> {
    if query.is_empty() {
        return Some(Vec::new());
    }
    let mut indices = Vec::new();
    let mut next = 0;
    for (offset, c) in value.char_indices() {
        let lowered = c.to_lowercase().next().unwrap_or(c);
        if lowered == query[next] {
            indices.extend(offset..offset + c.len_utf8());
            next += 1;
            if next == query.len() {
                return Some(indices);
            }
        }
    }
    None
}

/// `getProjectFilePickerMatches`: files in the server's order, with what the query lights up.
pub fn file_matches(entries: &[Value], query: &str) -> Vec<FileMatch> {
    let trimmed = query.trim().trim_start_matches(['@', '.', '/']);
    let chars: Vec<char> = trimmed
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    entries
        .iter()
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("file"))
        .filter_map(|entry| entry.get("path")?.as_str())
        .take(FILE_LIMIT)
        .map(|path| {
            let name = path.rsplit('/').next().unwrap_or(path).to_owned();
            FileMatch {
                name_indices: match_indices(&name, &chars).unwrap_or_default(),
                path_indices: match_indices(path, &chars).unwrap_or_default(),
                path: path.to_owned(),
                name,
            }
        })
        .collect()
}

/// `groupMatchRanges` over byte offsets.
fn ranges(indices: &[usize]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for &index in indices {
        match out.last_mut() {
            Some(last) if last.end == index => last.end = index + 1,
            _ => out.push(index..index + 1),
        }
    }
    out
}

/// One `ProjectContentMatch`, its ranges turned from UTF-16 offsets into byte offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct ContentMatch {
    pub path: String,
    pub line: u32,
    pub text: SharedString,
    pub ranges: Vec<Range<usize>>,
}

/// A JavaScript string offset as a byte offset into `text`.
fn utf16_to_byte(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (byte, c) in text.char_indices() {
        if units >= offset {
            return byte;
        }
        units += c.len_utf16();
    }
    text.len()
}

impl ContentMatch {
    fn parse(value: &Value) -> Option<Self> {
        let text = value.get("lineContent")?.as_str()?.to_owned();
        let mut ranges: Vec<Range<usize>> = value
            .get("matchRanges")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|r| {
                        let start = r.get("start")?.as_u64()? as usize;
                        let end = r.get("end")?.as_u64()? as usize;
                        Some(utf16_to_byte(&text, start)..utf16_to_byte(&text, end))
                    })
                    .filter(|r| r.end > r.start)
                    .collect()
            })
            .unwrap_or_default();
        // `normalizeRanges`: sorted, overlapping ranges merged.
        ranges.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        Some(Self {
            path: value.get("path")?.as_str()?.to_owned(),
            line: value.get("lineNumber")?.as_u64()? as u32,
            text: text.into(),
            ranges: merged,
        })
    }
}

#[derive(Default)]
struct Results {
    /// The query these results answer.
    query: Option<String>,
    files: Vec<FileMatch>,
    matches: Vec<ContentMatch>,
    truncated: bool,
    invalid_regex: bool,
    error: Option<String>,
}

pub struct SearchView {
    stores: Stores,
    mode: Mode,
    back: Option<Back>,
    input: Entity<InputState>,
    query: String,
    cwd: Option<String>,
    project_name: String,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    results: Results,
    pending: bool,
    selected: usize,
    list: ListState,
    rows: Rc<Vec<Row>>,
    task: Option<Task<()>>,
    needs_focus: bool,
    _subscriptions: Vec<Subscription>,
}

/// The content results as drawn: a file's header, then its matches.
#[derive(Clone)]
enum Row {
    /// The picker's group heading, the project's name.
    Label,
    Group { path: String, count: usize },
    Match(usize),
    Padding,
}

struct Global_(Entity<SearchView>);

impl Global for Global_ {}

/// `filePicker.toggle` / `projectSearch.toggle`: opens the search, switches to the other one,
/// or closes it when it already shows.
pub fn toggle(mode: Mode, back: Option<Back>, window: &mut Window, cx: &mut App) {
    if let Some(view) = cx.try_global::<Global_>().map(|g| g.0.clone())
        && view.read(cx).mode == mode
    {
        close(cx);
        return;
    }
    let view = cx.new(|cx| SearchView::new(mode, back, window, cx));
    // The keyboard goes to the search at once, before anything typed reaches the composer.
    let focus = view.read(cx).input.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
    cx.set_global(Global_(view));
    cx.refresh_windows();
}

pub fn close(cx: &mut App) {
    if cx.try_global::<Global_>().is_some() {
        cx.remove_global::<Global_>();
        cx.refresh_windows();
    }
}

/// The open search over the window, for the workspace to draw last.
pub fn views(window: &Window, cx: &App) -> Option<AnyElement> {
    let view = cx.try_global::<Global_>()?.0.clone();
    let (top, bottom) = crate::ui::palette::insets(window.viewport_size());
    Some(
        div()
            .id("search-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .map(|d| crate::ui::popup::dialog_backdrop(d, cx))
            .flex()
            .flex_col()
            .items_center()
            .px_4()
            .pt(top)
            .pb(bottom)
            .on_click(|_, _, cx| close(cx))
            .child(
                div()
                    .id("search-card")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(view),
            )
            .into_any_element(),
    )
}

impl SearchView {
    fn new(mode: Mode, back: Option<Back>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let target = SurfaceContext::resolve(&stores, cx);
        let placeholder = match (mode, target.cwd.is_some()) {
            (Mode::Files, _) => t("Search files…"),
            (Mode::Content, true) => t_with("Search in {project}", &[("project", &target.project_name)]),
            (Mode::Content, false) => t("Search project contents…"),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscriptions = vec![cx.subscribe(&input, |this, state, event: &InputEvent, cx| {
            match event {
                InputEvent::Change => {
                    let query = state.read(cx).value().to_string();
                    this.set_query(query, cx);
                }
                InputEvent::PressEnter { .. } => this.open_selected(cx),
                _ => {}
            }
        })];
        let mut this = Self {
            stores,
            mode,
            back,
            input,
            query: String::new(),
            cwd: target.cwd,
            project_name: target.project_name,
            case_sensitive: false,
            whole_word: false,
            regex: false,
            results: Results::default(),
            pending: false,
            selected: 0,
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            rows: Rc::default(),
            task: None,
            needs_focus: true,
            _subscriptions: subscriptions,
        };
        // An empty file query lists the workspace's recent files.
        if mode == Mode::Files {
            this.search(cx);
        }
        this
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        if query == self.query {
            return;
        }
        self.query = query;
        self.search(cx);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let Some(cwd) = self.cwd.clone() else { return };
        let (method, input) = match self.mode {
            Mode::Files => {
                let query: String = self.query.trim().chars().take(256).collect();
                (
                    "projects.searchEntries",
                    json!({"cwd": cwd, "query": query, "limit": FILE_LIMIT, "kind": "file"}),
                )
            }
            Mode::Content => {
                if self.query.trim().is_empty() || self.query.chars().count() > CONTENT_QUERY_MAX {
                    self.task = None;
                    self.pending = false;
                    self.results = Results::default();
                    self.rebuild(cx);
                    return;
                }
                (
                    "projects.searchContents",
                    json!({
                        "cwd": cwd,
                        "query": self.query,
                        "limit": CONTENT_LIMIT,
                        "caseSensitive": self.case_sensitive,
                        "wholeWord": self.whole_word,
                        "useRegex": self.regex,
                    }),
                )
            }
        };
        self.pending = true;
        let client = self.stores.client.clone();
        let query = self.query.clone();
        let mode = self.mode;
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let result = client.call_with_reply(method, input).recv().await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                let mut results = Results {
                    query: Some(query.clone()),
                    ..Default::default()
                };
                match result {
                    Ok(Ok(value)) => {
                        let list = |key: &str| {
                            value
                                .get(key)
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default()
                        };
                        results.truncated = value.get("truncated").and_then(Value::as_bool)
                            == Some(true);
                        match mode {
                            Mode::Files => results.files = file_matches(&list("entries"), &query),
                            Mode::Content => {
                                results.matches =
                                    list("matches").iter().filter_map(ContentMatch::parse).collect();
                                results.invalid_regex =
                                    this.regex && value.get("regexFallbackError").is_some();
                            }
                        }
                    }
                    Ok(Err(error)) => results.error = Some(error),
                    Err(_) => results.error = Some(t("Workspace query failed.")),
                }
                this.results = results;
                this.selected = 0;
                this.rebuild(cx);
            });
        }));
        cx.notify();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        match self.mode {
            Mode::Files if !self.results.files.is_empty() => {
                rows.push(Row::Label);
                rows.extend((0..self.results.files.len()).map(Row::Match));
            }
            Mode::Files => {}
            // The list draws only the rows in view, so every match is in it at once rather
            // than in `VISIBLE_MATCH_WINDOW` steps.
            Mode::Content => {
                rows.push(Row::Padding);
                let shown = self.results.matches.len();
                let mut index = 0;
                while index < shown {
                    let path = self.results.matches[index].path.clone();
                    // `groupMatches` over the matches drawn so far.
                    let count = self.results.matches[index..shown]
                        .iter()
                        .take_while(|m| m.path == path)
                        .count();
                    rows.push(Row::Group { path, count });
                    rows.extend((index..index + count).map(Row::Match));
                    index += count;
                }
                rows.push(Row::Padding);
            }
        }
        self.rows = Rc::new(rows);
        self.list.reset(self.rows.len());
        cx.notify();
    }

    fn count(&self) -> usize {
        match self.mode {
            Mode::Files => self.results.files.len(),
            Mode::Content => self.results.matches.len(),
        }
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.count();
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(count as isize) as usize;
        let selected = self.selected;
        if let Some(row) = self
            .rows
            .iter()
            .position(|row| matches!(row, Row::Match(i) if *i == selected))
        {
            self.list.scroll_to_reveal_item(row);
        }
        cx.notify();
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        // `canOpenMatches`: not while a search is still running or failed.
        if self.pending || self.results.error.is_some() {
            return;
        }
        let (path, line) = match self.mode {
            Mode::Files => match self.results.files.get(self.selected) {
                Some(file) => (file.path.clone(), None),
                None => return,
            },
            Mode::Content => match self.results.matches.get(self.selected) {
                Some(m) => (m.path.clone(), Some(m.line)),
                None => return,
            },
        };
        self.open(path, line, cx);
    }

    fn open(&mut self, path: String, line: Option<u32>, cx: &mut Context<Self>) {
        let stores = self.stores.clone();
        cx.defer(move |cx| {
            close(cx);
            if let Some(key) = super::panel_key(&stores, cx) {
                super::update(&stores, &key, cx, |panel| panel.open_file_at(&path, line));
            }
        });
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.back.clone();
        close(cx);
        if let Some(back) = back {
            back(window, cx);
        }
    }

    fn render_footer(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let kbd = |content: AnyElement| {
            div()
                .h(px(20.))
                .min_w(px(20.))
                .px_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .bg(theme.foreground.opacity(0.08))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(content)
        };
        let key = |text: &'static str| kbd(text.into_any_element());
        let arrow = |icon: Lucide| {
            kbd(lucide(icon)
                .size(px(12.))
                .text_color(theme.foreground)
                .into_any_element())
        };
        let group = |keys: Vec<Div>, label: String| h_flex().gap_1().children(keys).child(label);
        let back = match self.mode {
            Mode::Files => t_ctx("Back", "button, leaves the file picker"),
            Mode::Content => t("Back"),
        };
        h_flex()
            .h(px(FOOTER))
            .flex_none()
            .gap_2()
            .px_4()
            .border_t_1()
            .border_color(theme.foreground.opacity(0.07))
            .bg(theme.foreground.opacity(0.025))
            .rounded_b(px(15.))
            .tw_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_3()
                    .child(group(
                        vec![arrow(Lucide::ArrowUp), arrow(Lucide::ArrowDown)],
                        t_jsx("Navigate"),
                    ))
                    .child(group(vec![key("Enter")], t("Open file")))
                    .child(group(vec![key("Esc")], back)),
            )
    }

    /// `SearchOptionButton`: a segmented toggle with a monospace glyph.
    fn render_option(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        glyph: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let enabled = self.cwd.is_some();
        let (bg, fg, muted) = (theme.background, theme.foreground, theme.muted_foreground);
        let hover = theme.background.opacity(0.55);
        div()
            .id(id)
            .debug_selector(|| label.into())
            .h(px(24.))
            .min_w(px(28.))
            .px_1()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .font_family(theme.mono_font_family.clone())
            .tw_xs()
            .text_color(if active { fg } else { muted })
            .map(|d| {
                if active {
                    d.bg(bg).shadow_xs()
                } else if enabled {
                    d.hover(move |s| s.bg(hover).text_color(fg))
                } else {
                    d.opacity(0.64)
                }
            })
            .when(enabled, |d| d.cursor_pointer())
            .tooltip(tip(t(label)))
            .child(glyph)
            .when(enabled, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    match id {
                        "search-case" => this.case_sensitive = !this.case_sensitive,
                        "search-word" => this.whole_word = !this.whole_word,
                        _ => this.regex = !this.regex,
                    }
                    this.search(cx);
                }))
            })
            .into_any_element()
    }

    fn render_file_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(file) = self.results.files.get(index) else {
            return div().into_any_element();
        };
        let lit = self
            .results
            .query
            .as_deref()
            .is_some_and(|q| q.chars().any(|c| !c.is_whitespace()));
        let highlighted = |text: &str, indices: &[usize], base: Hsla| {
            let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
            if lit {
                runs.extend(ranges(indices).into_iter().map(|r| {
                    (
                        r,
                        HighlightStyle {
                            color: Some(theme.foreground),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        },
                    )
                }));
            }
            div()
                .min_w_0()
                .truncate()
                .text_color(if lit { theme.muted_foreground } else { base })
                .child(StyledText::new(text.to_owned()).with_highlights(runs))
        };
        let active = self.selected == index;
        let path = file.path.clone();
        div()
            .px_2()
            .child(
                h_flex()
                    .id(("file-pick", index))
                    .h(px(48.))
                    .px_2()
                    .py_1p5()
                    .gap_2()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.accent).text_color(theme.accent_foreground))
                    .child(
                        div()
                            .h(px(20.))
                            .pt(px(2.))
                            .flex_none()
                            .self_start()
                            .flex()
                            .items_center()
                            .child(crate::ui::file_icon::file_icon(&file.path, false, cx)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .tw_sm()
                                    .child(highlighted(&file.name, &file.name_indices, theme.foreground)),
                            )
                            .child(div().h(px(16.)).tw_xs().child(highlighted(
                                &file.path,
                                &file.path_indices,
                                theme.muted_foreground.opacity(0.7),
                            ))),
                    )
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.selected != index {
                            this.selected = index;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.open(path.clone(), None, cx))),
            )
            .into_any_element()
    }

    fn render_content_row(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match row {
            Row::Padding => div().h(px(8.)).into_any_element(),
            Row::Label => div()
                .px_2()
                .child(
                    div()
                        .h(px(28.))
                        .px_2()
                        .py_1p5()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(self.project_name.clone()),
                )
                .into_any_element(),
            Row::Group { path, count } => {
                let (name, directory) = match path.rsplit_once('/') {
                    Some((dir, name)) => (name.to_owned(), dir.to_owned()),
                    None => (path.clone(), String::new()),
                };
                h_flex()
                    .h(px(32.))
                    .px_3()
                    .gap_2()
                    .tw_xs()
                    .child(crate::ui::file_icon::file_icon_sized(path, false, 14., cx))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(name),
                    )
                    .when(!directory.is_empty(), |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(directory),
                        )
                    })
                    .child(
                        div()
                            .ml_auto()
                            .flex_none()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(theme.muted)
                            .tw(10., 12.)
                            .text_color(theme.muted_foreground)
                            .child(count.to_string()),
                    )
                    .into_any_element()
            }
            Row::Match(index) => {
                let Some(found) = self.results.matches.get(*index) else {
                    return div().into_any_element();
                };
                let index = *index;
                let active = self.selected == index;
                let dark = theme.is_dark();
                let lang: SharedString = found
                    .path
                    .rsplit('/')
                    .next()
                    .and_then(|name| name.rsplit_once('.'))
                    .map(|(_, ext)| ext.to_ascii_lowercase())
                    .unwrap_or_default()
                    .into();
                let mut runs: Vec<(Range<usize>, HighlightStyle)> =
                    syntax::highlight(&lang, &found.text, dark).as_ref().clone();
                let mark = theme.primary.opacity(0.25);
                runs = overlay(runs, &found.ranges, mark);
                let open_ok = !self.pending && self.results.error.is_none();
                let (path, line) = (found.path.clone(), found.line);
                h_flex()
                    .id(("content-match", index))
                    .h(px(28.))
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .gap_3()
                    .font_family(theme.mono_font_family.clone())
                    .tw_xs()
                    .when(active, |d| d.bg(theme.accent).text_color(theme.accent_foreground))
                    .when(!active, |d| {
                        let hover = theme.accent.opacity(0.6);
                        d.hover(move |s| s.bg(hover))
                    })
                    .when(open_ok, |d| d.cursor_pointer())
                    .child(
                        div()
                            .w(px(40.))
                            .flex_none()
                            .text_right()
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child(found.line.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .whitespace_nowrap()
                            .text_color(syntax::foreground(dark))
                            .child(StyledText::new(found.text.clone()).with_highlights(runs)),
                    )
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.selected != index {
                            this.selected = index;
                            cx.notify();
                        }
                    }))
                    .when(open_ok, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.open(path.clone(), Some(line), cx)
                        }))
                    })
                    .into_any_element()
            }
        }
    }

    fn render_status(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let has_query = !self.query.trim().is_empty();
        let show = self.cwd.is_some()
            && (has_query || self.pending || self.results.error.is_some());
        if self.mode != Mode::Content || !show {
            return None;
        }
        let files = {
            let mut paths: Vec<&str> = self.results.matches.iter().map(|m| m.path.as_str()).collect();
            paths.dedup();
            paths.len()
        };
        let results = self.results.matches.len();
        let (text, danger) = if self.pending {
            (t_jsx("Searching…"), false)
        } else if let Some(error) = &self.results.error {
            (error.clone(), true)
        } else if self.query.chars().count() > CONTENT_QUERY_MAX {
            (
                t_with("Search is limited to {count} characters.", &[("count", &number(CONTENT_QUERY_MAX))]),
                true,
            )
        } else if self.results.invalid_regex {
            (t_jsx("Invalid regular expression"), true)
        } else {
            let source = if self.results.truncated {
                "{results}+ results in {files} files"
            } else {
                "{results} results in {files} files"
            };
            let count = |n| crate::i18n::number_in(n, "en-US");
            (t_with(source, &[("results", &count(results)), ("files", &count(files))]), false)
        };
        Some(
            h_flex()
                .h(px(36.))
                .flex_none()
                .px_3()
                .gap_2()
                .border_b_1()
                .border_color(theme.border)
                .tw_xs()
                .text_color(if danger {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .when(self.pending, |d| {
                    d.child(
                        lucide(Lucide::LoaderCircle)
                            .size(px(14.))
                            .text_color(theme.muted_foreground),
                    )
                })
                .child(text)
                .into_any_element(),
        )
    }

    fn empty_message(&self) -> String {
        if self.cwd.is_none() {
            return t_jsx("Open a project to search its files.");
        }
        match self.mode {
            Mode::Files => {
                if let Some(error) = &self.results.error {
                    error.clone()
                } else if self.pending || self.results.query.is_none() {
                    if self.query.trim().is_empty() {
                        t("Indexing workspace files…")
                    } else {
                        t("Searching workspace files…")
                    }
                } else if self.query.trim().is_empty() {
                    t("No files found.")
                } else {
                    t("No matching files.")
                }
            }
            Mode::Content => {
                if !self.query.trim().is_empty() && !self.pending && self.results.error.is_none()
                {
                    t("No results found.")
                } else {
                    t("Type to search across your project.")
                }
            }
        }
    }
}

/// The search's marks laid over the line's syntax colors (`HighlightedTokens`' `<mark>`).
fn overlay(
    syntax: Vec<(Range<usize>, HighlightStyle)>,
    marks: &[Range<usize>],
    mark: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if marks.is_empty() {
        return syntax;
    }
    let mut cuts: Vec<usize> = syntax
        .iter()
        .flat_map(|(r, _)| [r.start, r.end])
        .chain(marks.iter().flat_map(|r| [r.start, r.end]))
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    for pair in cuts.windows(2) {
        let range = pair[0]..pair[1];
        let base = syntax
            .iter()
            .find(|(r, _)| r.start <= range.start && range.end <= r.end)
            .map(|(_, s)| *s);
        let marked = marks
            .iter()
            .any(|r| r.start <= range.start && range.end <= r.end);
        if base.is_none() && !marked {
            continue;
        }
        let mut style = base.unwrap_or_default();
        if marked {
            style.background_color = Some(mark);
        }
        out.push((range, style));
    }
    out
}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.needs_focus) {
            let input = self.input.clone();
            window.on_next_frame(move |window, cx| {
                input.update(cx, |state, cx| state.focus(window, cx))
            });
        }
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let dark = theme.is_dark();
        let viewport = window.viewport_size();
        let (top, bottom) = crate::ui::palette::insets(viewport);
        let room = f32::from(viewport.height - top - bottom);
        let count = self.count();
        let body: AnyElement = if count == 0 {
            div()
                .flex_1()
                .min_h(px(100.))
                .flex()
                .items_center()
                .justify_center()
                .px_6()
                .text_center()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(self.empty_message())
                .into_any_element()
        } else {
            let view = cx.entity().downgrade();
            let rows = self.rows.clone();
            let mode = self.mode;
            let list = list(self.list.clone(), move |index, _, cx| {
                let Some(view) = view.upgrade() else {
                    return div().into_any_element();
                };
                view.update(cx, |this, cx| match (mode, &rows[index]) {
                    (Mode::Files, Row::Match(i)) => this.render_file_row(*i, cx),
                    (_, row) => this.render_content_row(row, cx),
                })
            })
            .size_full();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .when(self.mode == Mode::Files, |d| d.py_2())
                .child(list)
                .child(crate::ui::widgets::scrollbar("search-scrollbar", &self.list, cx))
                .into_any_element()
        };
        let height = match self.mode {
            Mode::Content => Some(CONTENT_HEIGHT.min(room)),
            Mode::Files => None,
        };
        let files_height = (count as f32 * 48. + 28. + 16.)
            .max(100.)
            .min(TALL_LIST.min(0.76 * f32::from(viewport.height)));
        let shadow = if dark {
            vec![
                BoxShadow {
                    color: hsla(0., 0., 1., 0.04),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(0.),
                    spread_radius: px(0.),
                    inset: true,
                },
                BoxShadow {
                    color: hsla(0., 0., 0., 0.9),
                    offset: point(px(0.), px(24.)),
                    blur_radius: px(72.),
                    spread_radius: px(-20.),
                    inset: false,
                },
            ]
        } else {
            vec![BoxShadow {
                color: hsla(0., 0., 0., 0.65),
                offset: point(px(0.), px(24.)),
                blur_radius: px(64.),
                spread_radius: px(-24.),
                inset: false,
            }]
        };
        let options = (self.mode == Mode::Content).then(|| {
            h_flex()
                .absolute()
                .right(px(10.))
                .top(px(6.))
                .gap(px(2.))
                .p(px(2.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted.opacity(0.3))
                .child(self.render_option(
                    "search-case",
                    "Match case",
                    self.case_sensitive,
                    "Aa".into_any_element(),
                    cx,
                ))
                .child(self.render_option(
                    "search-word",
                    "Match whole word",
                    self.whole_word,
                    div()
                        .child(StyledText::new("ab").with_highlights([(
                            0..2,
                            HighlightStyle {
                                underline: Some(UnderlineStyle {
                                    thickness: px(2.),
                                    color: None,
                                    wavy: false,
                                }),
                                ..Default::default()
                            },
                        )]))
                        .into_any_element(),
                    cx,
                ))
                .child(self.render_option(
                    "search-regex",
                    "Use regular expression",
                    self.regex,
                    ".*".into_any_element(),
                    cx,
                ))
        });
        v_flex()
            .id(match self.mode {
                Mode::Files => "project-file-picker",
                Mode::Content => "project-content-search",
            })
            .key_context("CommandPalette")
            .w(px(crate::ui::palette::WIDTH.min(f32::from(viewport.width) - 32.)))
            .when_some(height, |d, h| d.h(px(h)))
            .rounded(px(16.))
            .border_1()
            .border_color(if dark {
                white().opacity(0.08)
            } else {
                theme.foreground.opacity(0.1)
            })
            .map(|d| crate::ui::popup::dialog_glass(d, cx))
            .shadow(shadow)
            .overflow_hidden()
            .text_color(theme.foreground)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.escape(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_selection(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_selection(1, cx);
                cx.stop_propagation();
            }))
            .child(
                div().h(px(INPUT_ROW)).flex_none().px_2().py_1p5().child(
                    div()
                        .relative()
                        .h(px(36.))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(10.))
                                .flex()
                                .items_center()
                                .child(
                                    lucide(Lucide::Search)
                                        .size(px(16.))
                                        .text_color(extra.icon_muted)
                                        .opacity(0.8),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .left(px(33.))
                                .when(options.is_some(), |d| d.right(px(120.)))
                                .child(
                                    Input::new(&self.input)
                                        .appearance(false)
                                        .disabled(self.cwd.is_none())
                                        .p_0()
                                        .pr(px(11.))
                                        .h(px(36.))
                                        .tw(14., 20.),
                                ),
                        )
                        .children(options),
                ),
            )
            .children(self.render_status(cx))
            .map(|d| match self.mode {
                Mode::Files if count > 0 => d.child(
                    div()
                        .h(px(files_height))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .child(body),
                ),
                _ => d.child(body),
            })
            .child(self.render_footer(cx))
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::{ContentMatch, file_matches, match_indices, overlay, ranges};
    use gpui_kit::{HighlightStyle, hsla};
    use serde_json::json;

    #[test]
    fn picker_lights_the_query_letters_in_order() {
        let query: Vec<char> = "mt".chars().collect();
        assert_eq!(match_indices("math.ts", &query), Some(vec![0, 2]));
        assert_eq!(match_indices("README", &query), None);
        let files = file_matches(
            &[
                json!({"path": "src/math.ts", "kind": "file"}),
                json!({"path": "src", "kind": "directory"}),
            ],
            "@ma",
        );
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "math.ts");
        assert_eq!(ranges(&files[0].name_indices), [0..2]);
        assert_eq!(ranges(&files[0].path_indices), [4..6]);
    }

    #[test]
    fn content_ranges_are_utf16_offsets() {
        let found = ContentMatch::parse(&json!({
            "path": "a.ts", "lineNumber": 3, "lineContent": "é = foo + foo",
            "matchRanges": [{"start": 4, "end": 7}, {"start": 5, "end": 7}, {"start": 10, "end": 13}],
        }))
        .unwrap();
        assert_eq!(&found.text[found.ranges[0].clone()], "foo");
        assert_eq!(found.ranges.len(), 2);
    }

    #[test]
    fn marks_keep_the_syntax_colors_under_them() {
        let color = HighlightStyle {
            color: Some(hsla(0., 1., 0.5, 1.)),
            ..Default::default()
        };
        let runs = overlay(vec![(0..6, color)], &[(2..4)], hsla(0., 0., 0., 0.25));
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[1].0, 2..4);
        assert_eq!(runs[1].1.color, color.color);
        assert!(runs[1].1.background_color.is_some());
    }
}
