//! A CSV or TSV file as a table (`DelimitedTablePreview` → `LargeTextViewer`'s
//! `VirtualTablePreview`): the records are indexed once off the UI thread, and only the rows and
//! columns in view are parsed and drawn. The first record is the header.

use crate::i18n::t_jsx;
use super::{loading, notice};
use crate::model::file_preview::{format_size, group_digits};
use crate::ui::widgets::{Typography, tip};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// `LARGE_TEXT_MAX_ROWS`, `LARGE_TEXT_MAX_COLUMNS` and the worker's `MAX_RECORD_BYTES`.
const MAX_ROWS: usize = 5_000_000;
pub const MAX_COLUMNS: usize = 1024;
const MAX_RECORD_BYTES: usize = 1024 * 1024;
/// `w-14`, the row numbers' column.
const ROW_HEADER: f32 = 56.;
const ROW_HEIGHT: f32 = 29.;
/// Parsed rows kept for scrolling back.
const KEEP_ROWS: usize = 512;

/// `createCsvPreviewDetector`.
#[derive(Default)]
struct Detector {
    header: (usize, usize),
    commas: usize,
    semicolons: usize,
    past_header: bool,
    data_records: usize,
    has_content: bool,
    /// 0 plain, 1 quoted, 2 a quote closed.
    quote: u8,
    after_field: bool,
    after_cr: bool,
}

impl Detector {
    fn end_record(&mut self) -> Option<u8> {
        let content = std::mem::take(&mut self.has_content);
        let commas = std::mem::take(&mut self.commas);
        let semicolons = std::mem::take(&mut self.semicolons);
        if !content {
            return None;
        }
        if !self.past_header {
            self.past_header = true;
            self.header = (commas, semicolons);
            return (semicolons == 0).then_some(b',');
        }
        self.data_records += 1;
        if semicolons != self.header.1 {
            return Some(b',');
        }
        (self.header.0 == 0 || commas != self.header.0).then_some(b';')
    }

    fn push(&mut self, text: &str) -> Option<u8> {
        for c in text.chars() {
            if self.after_cr {
                self.after_cr = false;
                if c == '\n' {
                    continue;
                }
            }
            if self.quote == 1 {
                self.has_content = true;
                if c == '"' {
                    self.quote = 2;
                }
                continue;
            }
            if self.quote == 2 {
                if c == '"' {
                    self.quote = 1;
                    continue;
                }
                self.quote = 0;
            }
            if c == '\n' || c == '\r' {
                if let Some(delimiter) = self.end_record() {
                    return Some(delimiter);
                }
                self.after_cr = c == '\r';
                self.after_field = false;
                continue;
            }
            self.has_content = true;
            if c == '"' && !self.after_field {
                self.quote = 1;
            } else if c == ',' {
                self.commas += 1;
            } else if c == ';' {
                self.semicolons += 1;
            }
            self.after_field = !(c == ',' || c == ';');
        }
        None
    }

    fn finish(&mut self, complete: bool) -> u8 {
        if complete
            && (!self.past_header || self.has_content)
            && self.quote != 1
            && let Some(delimiter) = self.end_record()
        {
            return delimiter;
        }
        if self.data_records > 0 || !self.past_header {
            return b',';
        }
        let (commas, semicolons) = self.header;
        if complete {
            return if semicolons > commas { b';' } else { b',' };
        }
        if commas == 0 && self.semicolons <= semicolons {
            b';'
        } else {
            b','
        }
    }
}

/// A CSV that separates with semicolons: records are compared with the header until one tells
/// the two apart; a lasting tie keeps commas.
pub fn detect_csv(text: &str, complete: bool) -> u8 {
    let mut detector = Detector::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    detector.push(text).unwrap_or_else(|| detector.finish(complete))
}

/// `parseDelimitedPreview` without detection: the records of `text`, at most `max_rows`.
pub fn parse_rows(text: &str, delimiter: u8, max_rows: usize, max_columns: usize) -> Vec<Vec<String>> {
    let delimiter = delimiter as char;
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut row_start = 0usize;
    let mut chars = text.char_indices().peekable();
    let end_cell = |row: &mut Vec<String>, cell: &mut String| {
        let cell = std::mem::take(cell);
        if row.len() < max_columns {
            row.push(cell);
        }
    };
    while let Some((index, c)) = chars.next() {
        if c == '"' {
            if quoted && chars.peek().map(|(_, c)| *c) == Some('"') {
                cell.push('"');
                chars.next();
                continue;
            }
            if quoted || cell.is_empty() {
                quoted = !quoted;
                continue;
            }
        }
        if !quoted && (c == delimiter || c == '\n' || c == '\r') {
            end_cell(&mut row, &mut cell);
            if c != delimiter {
                rows.push(std::mem::take(&mut row));
                let mut next = index + 1;
                if c == '\r' && chars.peek().map(|(_, c)| *c) == Some('\n') {
                    chars.next();
                    next += 1;
                }
                row_start = next;
                if rows.len() == max_rows {
                    return rows;
                }
            }
        } else if cell.len() <= MAX_RECORD_BYTES {
            cell.push(c);
        }
    }
    if row_start < text.len() {
        end_cell(&mut row, &mut cell);
        rows.push(row);
    }
    rows
}

/// The worker's index: where each record starts, and the widest record's column count.
#[derive(Debug, PartialEq)]
pub struct Index {
    pub delimiter: u8,
    /// Record starts, then the end; `count` records.
    pub offsets: Vec<usize>,
    pub columns: usize,
    pub columns_truncated: bool,
}

impl Index {
    pub fn count(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }
}

/// `largeText.worker`'s `open` over text already read.
pub fn index(text: &str, delimiter: u8) -> Result<Index, &'static str> {
    let delimiter = if delimiter == b',' {
        detect_csv(&text[..floor_boundary(text, 1024 * 1024)], text.len() <= 1024 * 1024)
    } else {
        delimiter
    };
    let bytes = text.as_bytes();
    let mut offsets = vec![if text.starts_with('\u{feff}') { 3 } else { 0 }];
    let (mut state, mut field_start, mut cr) = (0u8, true, false);
    let (mut columns, mut row_columns) = (1usize, 1usize);
    for (pos, &byte) in bytes.iter().enumerate().skip(offsets[0]) {
        if byte == 0 {
            return Err("This file contains binary data.");
        }
        let last = offsets.last().copied().unwrap_or(0);
        if pos - last > MAX_RECORD_BYTES {
            return Err("A line or record exceeds the 1 MB preview limit.");
        }
        if cr {
            cr = false;
            if byte == b'\n' {
                if let Some(last) = offsets.last_mut() {
                    *last = pos + 1;
                }
                continue;
            }
        }
        if state == 1 {
            if byte == b'"' {
                state = 2;
            }
            continue;
        }
        if state == 2 {
            if byte == b'"' {
                state = 1;
                continue;
            }
            state = 0;
        }
        if byte == b'"' && field_start {
            state = 1;
            field_start = false;
            continue;
        }
        if byte == delimiter {
            row_columns += 1;
            field_start = true;
            continue;
        }
        if byte == b'\n' || byte == b'\r' {
            if offsets.len() > MAX_ROWS {
                return Err("Text previews support up to 5 million rows.");
            }
            offsets.push(pos + 1);
            columns = columns.max(row_columns);
            row_columns = 1;
            field_start = true;
            cr = byte == b'\r';
        } else {
            field_start = false;
        }
    }
    if bytes.len() > offsets.last().copied().unwrap_or(0) {
        offsets.push(bytes.len());
        columns = columns.max(row_columns);
    }
    Ok(Index {
        delimiter,
        offsets,
        columns: columns.min(MAX_COLUMNS),
        columns_truncated: columns > MAX_COLUMNS,
    })
}

fn floor_boundary(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// `{count, plural, one {{formatted} row} other {{formatted} rows}}`.
pub fn rows_label(count: u64) -> String {
    crate::i18n::t_with(
        "{count, plural, one {{formatted} row} other {{formatted} rows}}",
        &[("count", &count.to_string()), ("formatted", &group_digits(count))],
    )
}

/// `{count, plural, one {{formatted} column} other {{formatted} columns}}`.
pub fn columns_label(count: u64) -> String {
    crate::i18n::t_with(
        "{count, plural, one {{formatted} column} other {{formatted} columns}}",
        &[("count", &count.to_string()), ("formatted", &group_digits(count))],
    )
}

/// `columnLabel`: A, B, … Z, AA, AB.
pub fn column_label(mut index: usize) -> String {
    let mut label = Vec::new();
    loop {
        label.push(b'A' + (index % 26) as u8);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    label.reverse();
    String::from_utf8(label).unwrap_or_default()
}

enum State {
    Indexing,
    Ready(Rc<Index>),
    Failed(String),
}

/// A spreadsheet's cells (`VirtualTablePreview` without a header): columns are lettered and rows
/// numbered by their place in the sheet.
pub struct Cells {
    pub rows: Vec<Vec<String>>,
    pub columns: usize,
    pub row_indexes: Option<Vec<usize>>,
    pub column_indexes: Option<Vec<usize>>,
}

pub struct TablePreview {
    name: SharedString,
    text: SharedString,
    cells: Option<Rc<Cells>>,
    state: State,
    list: ListState,
    horizontal: ScrollHandle,
    width: Rc<Cell<f32>>,
    /// Column widths for the width they were measured at.
    sizes: Option<(f32, Rc<Vec<f32>>)>,
    rows: RefCell<HashMap<usize, Rc<Vec<SharedString>>>>,
    /// The columns drawn in the last frame; rows measure again when it changes.
    window: Cell<(usize, usize)>,
    /// Made with the first frame; Select All and Copy reach the table through it.
    focus: Option<FocusHandle>,
    /// `selectRenderedContentOnSelectAll` selected the whole table, so Copy copies the file.
    all: bool,
    _index: Task<()>,
}

impl TablePreview {
    pub fn new(name: String, text: SharedString, delimiter: u8, cx: &mut Context<Self>) -> Self {
        let source = text.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { index(&source, delimiter) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(index) => {
                        this.list.reset(index.count().saturating_sub(1));
                        State::Ready(Rc::new(index))
                    }
                    Err(error) => State::Failed(error.into()),
                };
                cx.notify();
            });
        });
        Self {
            name: name.into(),
            text,
            cells: None,
            state: State::Indexing,
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            horizontal: ScrollHandle::new(),
            width: Rc::new(Cell::new(0.)),
            sizes: None,
            rows: RefCell::default(),
            window: Cell::new((0, 0)),
            focus: None,
            all: false,
            _index: task,
        }
    }

    /// A sheet's cells, shown without a header row.
    pub fn cells(name: String, cells: Cells) -> Self {
        let count = cells.rows.len();
        let index = Index {
            delimiter: b',',
            offsets: vec![0; count + 1],
            columns: cells.columns.min(MAX_COLUMNS),
            columns_truncated: false,
        };
        Self {
            name: name.into(),
            text: SharedString::default(),
            cells: Some(Rc::new(cells)),
            state: State::Ready(Rc::new(index)),
            list: ListState::new(count, ListAlignment::Top, px(800.)),
            horizontal: ScrollHandle::new(),
            width: Rc::new(Cell::new(0.)),
            sizes: None,
            rows: RefCell::default(),
            window: Cell::new((0, 0)),
            focus: None,
            all: false,
            _index: Task::ready(()),
        }
    }

    fn row(&self, index: &Index, row: usize) -> Rc<Vec<SharedString>> {
        if let Some(found) = self.rows.borrow().get(&row) {
            return found.clone();
        }
        if let Some(cells) = &self.cells {
            let found: Rc<Vec<SharedString>> = Rc::new(
                cells
                    .rows
                    .get(row)
                    .map(|row| row.iter().map(|cell| SharedString::from(cell.clone())).collect())
                    .unwrap_or_default(),
            );
            let mut rows = self.rows.borrow_mut();
            if rows.len() >= KEEP_ROWS {
                rows.clear();
            }
            rows.insert(row, found.clone());
            return found;
        }
        let start = index.offsets.get(row).copied().unwrap_or(0);
        let end = index.offsets.get(row + 1).copied().unwrap_or(start);
        let text = self.text.get(start..end).unwrap_or_default();
        let cells: Vec<SharedString> = parse_rows(text, index.delimiter, 1, MAX_COLUMNS)
            .into_iter()
            .next()
            .unwrap_or_default()
            .into_iter()
            .map(SharedString::from)
            .collect();
        let cells = Rc::new(cells);
        let mut rows = self.rows.borrow_mut();
        if rows.len() >= KEEP_ROWS {
            rows.clear();
        }
        rows.insert(row, cells.clone());
        cells
    }

    /// The hidden measuring table: the header and its first 19 rows at their widest, kept to
    /// `min-w-32 max-w-80`, then stretched across the table's width.
    fn measure(&self, index: &Index, width: f32, window: &Window, cx: &App) -> Vec<f32> {
        let columns = index.columns;
        let even = (width - ROW_HEADER) / columns.clamp(1, 6) as f32;
        let fallback = even.clamp(128., 320.);
        if columns > 30 || index.count() == 0 || self.cells.is_some() {
            return vec![fallback; columns];
        }
        let theme = cx.theme();
        let text_width = |text: &str, weight: FontWeight| -> f32 {
            let font = Font {
                family: theme.font_family.clone(),
                weight,
                ..Font::default()
            };
            text.split('\n')
                .map(|line| {
                    let run = TextRun {
                        len: line.len(),
                        font: font.clone(),
                        color: Hsla::default(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    f32::from(
                        window
                            .text_system()
                            .shape_line(SharedString::from(line.to_owned()), px(12.), &[run], None)
                            .width,
                    )
                })
                .fold(0., f32::max)
        };
        let mut sizes: Vec<f32> = self
            .row(index, 0)
            .iter()
            .take(columns)
            .map(|cell| text_width(cell, FontWeight::MEDIUM))
            .collect();
        sizes.resize(columns, 0.);
        for row in 1..index.count().min(20) {
            for (column, cell) in self.row(index, row).iter().take(columns).enumerate() {
                sizes[column] = sizes[column].max(text_width(cell, FontWeight::NORMAL));
            }
        }
        let mut sizes: Vec<f32> = sizes.into_iter().map(|w| (w + 25.).clamp(128., 320.)).collect();
        let target = (width - ROW_HEADER).max(columns as f32 * 128.);
        let total: f32 = sizes.iter().sum();
        if total < target && total > 0. {
            let scale = target / total;
            for size in &mut sizes {
                *size *= scale;
            }
        }
        sizes
    }
}

fn cell(text: SharedString, width: f32, selected: Option<Hsla>) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .px_3()
        .py(px(6.))
        .border_r_1()
        .child(marked(text, selected))
}

/// Text under a select-all: its glyphs on the selection's color, as the browser paints it.
fn marked(text: SharedString, selected: Option<Hsla>) -> StyledText {
    let len = text.len();
    let styled = StyledText::new(text);
    match selected {
        Some(color) => styled.with_highlights([(
            0..len,
            HighlightStyle {
                background_color: Some(color),
                ..HighlightStyle::default()
            },
        )]),
        None => styled,
    }
}

impl TablePreview {
    /// `onCopyAll`: the file itself for a delimited file, the sheet as tab-separated text for
    /// a spreadsheet's cells.
    fn copy_all_text(&self) -> String {
        match &self.cells {
            None => self.text.to_string(),
            Some(cells) => super::sheet::to_tsv(
                &cells
                    .rows
                    .iter()
                    .map(|row| {
                        row.iter()
                            .map(|cell| (cell.clone(), super::sheet::is_signed_number_display(cell)))
                            .collect()
                    })
                    .collect::<Vec<_>>(),
            ),
        }
    }
}

impl Render for TablePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let index = match &self.state {
            State::Indexing => return loading(cx),
            State::Failed(message) => return super::failure(message.clone(), None, cx),
            State::Ready(index) => index.clone(),
        };
        let width = self.width.get();
        let watch = {
            let width = self.width.clone();
            let view = cx.entity().downgrade();
            canvas(
                move |bounds, window, cx| {
                    let shown = f32::from(bounds.size.width);
                    if (shown - width.get()).abs() > 0.5 {
                        width.set(shown);
                        let view = view.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = view.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        let cells = self.cells.clone();
        let selected = self.all.then_some(theme.selection);
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let rows = index.count().saturating_sub(1);
        let status = format!(
            "{} · {} · {}",
            rows_label(rows as u64),
            columns_label(index.columns as u64),
            format_size(self.text.len() as u64),
        );
        let header_bar = h_flex()
            .min_h(px(40.))
            .flex_none()
            .flex_wrap()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(status);
        let mut column = v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .size_full()
            .when(cells.is_none(), |d| d.child(header_bar))
            .when(index.columns_truncated, |d| {
                d.child(notice(
                    t_jsx("Showing the first 1,024 columns. Source and Save retain every column."),
                    cx,
                ))
            });
        if index.count() == 0 {
            return column
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_6()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("This file is empty.")),
                )
                .into_any_element();
        }
        if width <= 0. {
            return column
                .child(div().relative().flex_1().min_h_0().child(watch))
                .into_any_element();
        }
        let sizes = match &self.sizes {
            Some((at, sizes)) if (*at - width).abs() < 0.5 && sizes.len() == index.columns => {
                sizes.clone()
            }
            _ => {
                let sizes = Rc::new(self.measure(&index, width, window, cx));
                self.sizes = Some((width, sizes.clone()));
                self.list.remeasure();
                sizes
            }
        };
        let mut offsets = Vec::with_capacity(sizes.len() + 1);
        offsets.push(0.);
        for size in sizes.iter() {
            offsets.push(offsets.last().copied().unwrap_or(0.) + size);
        }
        let total = offsets.last().copied().unwrap_or(0.);
        let left = -f32::from(self.horizontal.offset().x);
        let first = offsets
            .iter()
            .skip(1)
            .position(|end| *end > left - ROW_HEADER)
            .unwrap_or(0)
            .saturating_sub(1);
        let last = offsets
            .iter()
            .position(|offset| *offset >= left + width - ROW_HEADER)
            .map_or(index.columns, |at| (at + 1).min(index.columns));
        if self.window.replace((first, last)) != (first, last) {
            self.list.remeasure();
        }
        let table_width = width.max(total + ROW_HEADER);
        let border = theme.border;
        let faint = theme.border.opacity(0.4);
        let row_rule = theme.border.opacity(0.6);
        let stripe = theme.muted.opacity(0.3);
        let header = match &cells {
            Some(_) => Rc::new(Vec::new()),
            None => self.row(&index, 0),
        };
        let lettered = cells.clone();
        let header_row = h_flex()
            .relative()
            .min_h(px(ROW_HEIGHT))
            .flex_none()
            .items_stretch()
            .border_b_1()
            .border_color(border)
            .bg(theme.background.blend(theme.muted.opacity(0.6)))
            .font_weight(FontWeight::MEDIUM)
            .child(
                div()
                    .relative()
                    .left(px(left))
                    .w(px(ROW_HEADER))
                    .flex_none()
                    .border_r_1()
                    .border_color(border)
                    .bg(theme.background),
            )
            .child(div().w(px(offsets[first])).flex_none())
            .children((first..last).map(|column| {
                let source = lettered
                    .as_ref()
                    .and_then(|cells| cells.column_indexes.as_ref()?.get(column).copied())
                    .unwrap_or(column);
                let label: SharedString = header
                    .get(column)
                    .cloned()
                    .unwrap_or_else(|| column_label(source).into());
                cell(label.clone(), sizes[column], selected)
                    .id(("table-header", column))
                    .border_color(faint)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .tooltip(tip(label))
            }));
        let view = cx.entity().downgrade();
        let body_sizes = sizes.clone();
        let body_index = index.clone();
        let body = list(self.list.clone(), move |item, _, cx| {
            let Some(view) = view.upgrade() else {
                return div().into_any_element();
            };
            let (row, number) = match &cells {
                Some(sheet) => (
                    item,
                    sheet.row_indexes.as_ref().and_then(|r| r.get(item).copied()).unwrap_or(item) + 1,
                ),
                None => (item + 1, item + 1),
            };
            let values = view.read(cx).row(&body_index, row);
            let leading: f32 = body_sizes[..first].iter().sum();
            h_flex()
                .min_h(px(ROW_HEIGHT))
                .items_stretch()
                .border_b_1()
                .border_color(row_rule)
                .when(item % 2 == 1, |d| d.bg(stripe))
                .child(
                    div()
                        .relative()
                        .left(px(left))
                        .w(px(ROW_HEADER))
                        .flex_none()
                        .px_2()
                        .py(px(6.))
                        .border_r_1()
                        .border_color(border)
                        .bg(theme.background)
                        .text_right()
                        .text_color(theme.muted_foreground)
                        .child(marked(number.to_string().into(), selected)),
                )
                .child(div().w(px(leading)).flex_none())
                .children((first..last).map(|column| {
                    cell(values.get(column).cloned().unwrap_or_default(), body_sizes[column], selected)
                        .border_color(faint)
                        .text_color(theme.foreground)
                }))
                .into_any_element()
        })
        .flex_1()
        .min_h_0()
        .w_full();
        column = column.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(watch)
                .child(
                    div()
                        .id(("table-scroll", self.name.len()))
                        .debug_selector(|| "Table".into())
                        .track_focus(&focus)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                if let Some(focus) = &this.focus {
                                    window.focus(focus, cx);
                                }
                                if std::mem::take(&mut this.all) {
                                    cx.notify();
                                }
                            }),
                        )
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            let keys = &event.keystroke;
                            if keys.modifiers.secondary(cx) && !keys.modifiers.alt && keys.key == "a" {
                                cx.stop_propagation();
                                this.all = true;
                                cx.notify();
                            }
                        }))
                        .on_action(cx.listener(|this, _: &gpui_kit::base::input::Copy, _, cx| {
                            if this.all {
                                cx.write_to_clipboard(ClipboardItem::new_string(this.copy_all_text()));
                            } else {
                                cx.propagate();
                            }
                        }))
                        .size_full()
                        .overflow_x_scroll()
                        .restrict_scroll_to_axis()
                        .track_scroll(&self.horizontal)
                        .child(
                            v_flex()
                                .w(px(table_width))
                                .h_full()
                                .tw_xs()
                                .child(header_row)
                                .child(body),
                        ),
                )
                .child(crate::ui::widgets::scrollbar("table-scrollbar", &self.list, cx)),
        );
        column.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Cells, TablePreview, column_label, detect_csv, index, parse_rows};

    #[test]
    fn copy_all_copies_the_whole_sheet() {
        let rows = vec![vec!["a".into(), "-1".into()], vec!["=x".into(), "b\tc".into()]];
        let table = TablePreview::cells(
            "Sheet".into(),
            Cells { rows, columns: 2, row_indexes: None, column_indexes: None },
        );
        assert_eq!(table.copy_all_text(), "a\t-1\r\n'=x\t\"b\tc\"");
    }

    #[test]
    fn records_parse_like_parse_delimited_preview() {
        let rows = parse_rows("a,b\n\"x,1\",\"say \"\"hi\"\"\"\r\nlast", b',', 100, 30);
        assert_eq!(
            rows,
            vec![
                vec!["a".to_owned(), "b".into()],
                vec!["x,1".into(), "say \"hi\"".into()],
                vec!["last".into()],
            ]
        );
        assert_eq!(parse_rows("a\tb", b'\t', 100, 1), vec![vec!["a".to_owned()]]);
    }

    #[test]
    fn semicolon_csvs_are_detected() {
        assert_eq!(detect_csv("a;b\n1;2\n", true), b';');
        assert_eq!(detect_csv("a,b\n1,2\n", true), b',');
        assert_eq!(detect_csv("a;b,c\n1;2,3\n", true), b',');
        assert_eq!(detect_csv("\u{feff}name;price\n\"x;y\";2\n", true), b';');
    }

    #[test]
    fn the_index_finds_records_and_the_widest_row() {
        let text = "h1,h2\n1,\"multi\nline\"\r\n2,3,4";
        let index = index(text, b',').unwrap();
        assert_eq!(index.count(), 3);
        assert_eq!(index.columns, 3);
        assert_eq!(&text[index.offsets[1]..index.offsets[2]], "1,\"multi\nline\"\r\n");
        assert!(super::index("a\0b", b',').is_err());
        assert_eq!(column_label(0), "A");
        assert_eq!(column_label(27), "AB");
        assert_eq!(super::rows_label(1), "1 row");
        assert_eq!(super::columns_label(1200), "1,200 columns");
    }
}
