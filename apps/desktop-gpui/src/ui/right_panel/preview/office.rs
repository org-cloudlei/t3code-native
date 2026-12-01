//! Word, PowerPoint and Excel files (`OfficeViewer` → `WordDocument`, `Presentation`,
//! `Spreadsheet`): BetterOffice, the engine the web runs as WebAssembly, opens the file on a
//! thread of its own and paints pages, slides or the visible part of a sheet with its tiny-skia
//! backends. Pages fit the pane's width, never past 100%, and draw only near the visible part.

use super::{Target, action, fetch, loading, sheet, unsupported};
use crate::model::file_preview::Office;
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// `OFFICE_PREVIEW_MAX_BYTES`.
const MAX_BYTES: u64 = 50 * 1024 * 1024;
/// `OfficePages`: `gap-4`, `py-6`, and the 48px a page keeps from the pane's sides.
const GAP: f32 = 16.;
const PAD_Y: f32 = 24.;
const SIDES: f32 = 48.;
const MAX_PAGES: usize = 1000;
const MAX_SLIDES: usize = 500;
/// Pages kept decoded around the visible ones.
const KEPT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Word,
    Slides,
    Sheets,
}

impl Format {
    pub fn of(office: Office) -> Option<Self> {
        match office {
            Office::Docx => Some(Format::Word),
            Office::Pptx => Some(Format::Slides),
            Office::Xlsx => Some(Format::Sheets),
            _ => None,
        }
    }
}

enum Job {
    /// A page or slide at a pixel scale.
    Page { index: usize, scale: f32 },
    /// The part of a sheet at `(x, y)` of `size`, in CSS pixels.
    View {
        sheet: usize,
        origin: (f32, f32),
        size: (f32, f32),
        scale: f32,
    },
    /// A sheet's used range, merged cells and hidden tracks (`show`).
    Layout { sheet: usize },
    /// The cells of a range as tab-separated text (`copy`).
    Copy { sheet: usize, range: sheet::Range },
    /// Where a cell starts and where the one past it starts (`position`).
    Position { sheet: usize, cell: sheet::Addr },
    /// Where a Word bookmark sits (`bookmark`).
    Bookmark(String),
    /// A row or column `delta` pixels longer, in the preview only (`resize`).
    Resize { sheet: usize, axis: sheet_grid::Axis, index: u32, delta: f32 },
}

/// `SheetLayout`'s cells: what selection needs to know of a sheet.
#[derive(Clone, Debug, Default)]
pub struct SheetLayout {
    pub used: Option<sheet::Range>,
    pub merges: Vec<sheet::Range>,
    pub hidden: sheet::Hidden,
    pub frozen: sheet_grid::Frozen,
    /// Where the sheet was scrolled when it was saved.
    pub initial: Point2,
}

fn sheet_layout(workbook: &betteroffice_xlsx::Workbook, id: betteroffice_xlsx::SheetId) -> SheetLayout {
    let Ok(found) = workbook.sheet(id) else {
        return SheetLayout::default();
    };
    let range = |r: &betteroffice_xlsx::CellRange| sheet::Range {
        top: r.start.row,
        left: r.start.col,
        bottom: r.end.row,
        right: r.end.col,
    };
    let span = |(start, end): (u32, u32)| sheet::Span { start, end };
    let info = workbook.sheet_info_for(id).ok();
    SheetLayout {
        frozen: info.as_ref().map_or_else(Default::default, |info| sheet_grid::Frozen {
            rows: info.frozen_rows,
            cols: info.frozen_cols,
        }),
        initial: info.as_ref().map_or((0., 0.), |info| (info.initial_scroll_x, info.initial_scroll_y)),
        used: found.used_range().as_ref().map(range),
        merges: found.merges.iter().map(range).collect(),
        hidden: sheet::Hidden {
            rows: found.hidden_row_spans(0..=sheet::LAST.row).map(span).collect(),
            columns: found.hidden_col_spans(0..=sheet::LAST.col).map(span).collect(),
        },
    }
}

/// `workbookColumnDigitWidth`: the default cell style's widest digit, in CSS pixels.
fn digit_width(workbook: &betteroffice_xlsx::Workbook) -> f64 {
    let styles = &workbook.model().styles;
    let id = styles.cell_xfs.first().and_then(|xf| xf.font).unwrap_or(0) as usize;
    let font = styles.fonts.get(id).or(styles.fonts.first());
    let family = font.and_then(|font| font.name.as_deref()).map(sheet_grid::unescape_name);
    sheet_grid::column_digit_width(family.as_deref(), font.and_then(|font| font.size_pt))
}

/// The worker's `resize`: the track's new size into the workbook, the file never saved; the
/// sheet's new content size.
fn resize_track(
    workbook: &mut betteroffice_xlsx::Workbook,
    id: betteroffice_xlsx::SheetId,
    axis: sheet_grid::Axis,
    index: u32,
    delta: f32,
    digit: f64,
) -> Option<Point2> {
    use betteroffice_xlsx::{CalculationOptions, CellRef, Op};
    let column = axis == sheet_grid::Axis::Column;
    if index > if column { sheet::LAST.col } else { sheet::LAST.row } {
        return None;
    }
    let rect = workbook.cell_rect(id, CellRef::new(if column { 0 } else { index }, if column { index } else { 0 })).ok()?;
    let current = f64::from(if column { rect.w } else { rect.h });
    let size = sheet_grid::resized(axis, current, f64::from(delta), digit)?;
    let operation = if column {
        Op::SetColWidth { sheet: id, col: index, width: Some(size) }
    } else {
        Op::SetRowHeight { sheet: id, row: index, height: Some(size) }
    };
    workbook.apply_ops(vec![operation], CalculationOptions::default()).ok()?;
    let info = workbook.sheet_info_for(id).ok()?;
    Some((info.content_width, info.content_height))
}

/// The workbook worker's `copy`: the cells as they show, tab-separated; `None` when they cannot
/// be read.
fn copy_cells(workbook: &betteroffice_xlsx::Workbook, key: &str, range: sheet::Range) -> Option<String> {
    use betteroffice_xlsx::{CellPosition, CellValue, RangeAddress, RangeTarget, ReadRequest};
    if range.cells() > 200_000 {
        return None;
    }
    let request = ReadRequest {
        ranges: vec![RangeTarget {
            sheet_id: key.to_owned(),
            range: RangeAddress::RowCol {
                start: CellPosition { row: range.top, col: range.left },
                end: CellPosition { row: range.bottom, col: range.right },
            },
        }],
    };
    let read = workbook.read_cells(&request).ok()?.ok()?;
    let cells = &read.ranges.first()?.cells;
    let rows: Vec<Vec<(String, bool)>> = cells
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    let formula = matches!(cell.value, CellValue::Number { .. })
                        && sheet::is_signed_number_display(&cell.display_text);
                    (cell.display_text.clone(), formula)
                })
                .collect()
        })
        .collect();
    Some(sheet::to_tsv(&rows))
}

/// `SlideSummary`'s `hidden` and `notes`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlideNote {
    pub hidden: bool,
    pub notes: Option<SharedString>,
}

enum Event {
    /// Each page's size in CSS pixels; `more` while later pages are still being laid out, and
    /// `relaid` once the whole document's layout replaces the first pages'.
    Pages { sizes: Vec<(f32, f32)>, more: bool, relaid: bool },
    /// A Word page's text layer, painted with it.
    Words { index: usize, words: super::word::PageWords },
    /// Where a followed bookmark leads: its page and the height on it.
    Target(Option<(usize, f32)>),
    Slides(Vec<SlideNote>),
    Rendered {
        index: usize,
        scale: f32,
        image: Arc<RenderImage>,
    },
    /// A slide that does not paint (`SlidePainted`'s `failed`).
    PageFailed(usize),
    Sheets {
        names: Vec<String>,
        active: usize,
        content: Vec<(f32, f32)>,
    },
    View {
        sheet: usize,
        origin: (f32, f32),
        image: Arc<RenderImage>,
        tracks: Tracks,
    },
    Layout {
        sheet: usize,
        layout: SheetLayout,
    },
    /// A frame the engine could not draw.
    ViewFailed { sheet: usize, origin: Point2 },
    Copied(Option<String>),
    /// A sheet's content size after a resize, or `None` when the track could not be resized.
    Resized { sheet: usize, content: Option<Point2> },
    Position {
        sheet: usize,
        cell: sheet::Addr,
        start: Point2,
        next: Point2,
    },
    Failed(String),
}

/// The frame's columns and rows: each one's sheet index and its span in the frame; and its
/// links, as the cells they cover with their target and location.
#[derive(Clone, Debug, Default)]
pub struct Tracks {
    pub columns: Vec<(u32, f32, f32)>,
    pub rows: Vec<(u32, f32, f32)>,
    pub links: Vec<(sheet::Range, Option<String>, Option<String>)>,
}

/// `trackIndex` over a frame's offsets.
fn tracks(start: u32, indices: Option<&[u32]>, offsets: &[f32]) -> Vec<(u32, f32, f32)> {
    offsets
        .windows(2)
        .enumerate()
        .map(|(position, span)| {
            let index = indices
                .and_then(|indices| indices.get(position).copied())
                .unwrap_or(start + position as u32);
            (index, span[0], span[1])
        })
        .collect()
}

type Point2 = (f32, f32);
type Frame = (usize, Point2, Arc<RenderImage>, Tracks);

use super::sheet_grid::{self, HEADER_HEIGHT, HEADER_WIDTH};

/// `SpreadsheetGrid`'s state for the sheet on show.
#[derive(Default)]
struct Grid {
    layout: SheetLayout,
    selection: sheet::Selection,
    drag: Option<sheet_grid::Drag>,
    /// `role="status"`'s message, in English.
    notice: Option<&'static str>,
    /// The cell a link to this sheet named, selected once its layout arrives.
    target: Option<sheet::Addr>,
    /// How far a revealed cell scrolled the grid, which grows its scroll area.
    reach: Point2,
    /// The grid's window bounds, for hit tests.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// A header edge being dragged.
    resizing: Option<Resizing>,
    /// A resize the worker is still applying.
    resize_pending: bool,
    /// Whether the sheet has taken its saved scroll position.
    placed: bool,
}

/// A row or column edge being dragged: the track, where the press went down along the axis in
/// window pixels, the edge in the cells' coordinates, and how far the pointer moved.
#[derive(Clone, Copy, Debug)]
struct Resizing {
    axis: sheet_grid::Axis,
    index: u32,
    start: f32,
    edge: f32,
    delta: f32,
}

/// A Word page's text layer and its place in the window selection.
struct Words {
    text: Rc<super::text_layer::PageText>,
    links: Rc<Vec<super::word::LinkBox>>,
    layer: Option<Rc<super::text_layer::Layer>>,
}

/// PNG bytes as the BGRA image GPUI paints.
fn decode(png: &[u8]) -> Option<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

/// What the engine says when a file is not one it can read.
fn open_failure(error: impl std::fmt::Display) -> String {
    let text = error.to_string();
    if text.contains("too large") || text.contains("limit") {
        "The expanded document is too large to preview safely.".into()
    } else {
        "This file is damaged or is not a valid Office document.".into()
    }
}

/// Each slide's hidden flag and its notes, trimmed, when it has any.
fn slide_notes(slides: &[betteroffice_pptx::Slide]) -> Vec<SlideNote> {
    slides
        .iter()
        .map(|slide| SlideNote {
            hidden: slide.hidden.unwrap_or(false),
            notes: Some(slide.notes.trim()).filter(|notes| !notes.is_empty()).map(|notes| notes.to_owned().into()),
        })
        .collect()
}

/// The document's engine, which answers jobs until the view lets go of it.
fn serve(format: Format, bytes: Vec<u8>, jobs: async_channel::Receiver<Job>, events: async_channel::Sender<Event>) {
    let send = |event: Event| events.send_blocking(event).is_ok();
    match format {
        Format::Word => {
            let mut word = match super::word::Word::open(&bytes) {
                Ok(word) => word,
                Err(error) if error == "The document produced no pages" => {
                    send(Event::Failed(error));
                    return;
                }
                Err(error) => {
                    send(Event::Failed(open_failure(error)));
                    return;
                }
            };
            let pages = |word: &super::word::Word, relaid: bool| {
                let sizes = word.sizes();
                if sizes.len() > MAX_PAGES {
                    Event::Failed("Preview limited to 1,000 pages.".into())
                } else {
                    Event::Pages { sizes, more: word.loading(), relaid }
                }
            };
            if !send(pages(&word, false)) {
                return;
            }
            // The rest of the document lays out a step at a time between paint jobs.
            loop {
                let job = if word.loading() {
                    match jobs.try_recv() {
                        Ok(job) => Some(job),
                        Err(async_channel::TryRecvError::Empty) => None,
                        Err(async_channel::TryRecvError::Closed) => return,
                    }
                } else {
                    match jobs.recv_blocking() {
                        Ok(job) => Some(job),
                        Err(_) => return,
                    }
                };
                let sent = match job {
                    Some(Job::Page { index, scale }) => match word.paint(index, scale) {
                        Some((png, words)) => match decode(&png) {
                            Some(image) => send(Event::Words { index, words }) && send(Event::Rendered { index, scale, image }),
                            None => send(Event::PageFailed(index)),
                        },
                        None => send(Event::PageFailed(index)),
                    },
                    Some(Job::Bookmark(name)) => send(Event::Target(word.bookmark(&name))),
                    Some(_) => true,
                    None => match word.step() {
                        Ok(()) if word.loading() => true,
                        Ok(()) => send(pages(&word, true)),
                        Err(error) => send(Event::Failed(open_failure(error))),
                    },
                };
                if !sent {
                    return;
                }
            }
        }
        Format::Slides => {
            let options = betteroffice_pptx::OpenOptions::default();
            let deck = match betteroffice_pptx::Presentation::open_with_options(&bytes, &options) {
                Ok(deck) => deck,
                Err(error) => {
                    send(Event::Failed(open_failure(error)));
                    return;
                }
            };
            let count = deck.slides().len();
            if count == 0 || count > MAX_SLIDES {
                send(Event::Failed(
                    "Preview limited to presentations with 1 to 500 slides.".into(),
                ));
                return;
            }
            let render = |index: usize, scale: f32| {
                let options = betteroffice_pptx::RenderOptions {
                    scale,
                    ..Default::default()
                };
                deck.render_png(betteroffice_pptx::PngTarget { slide: index }, &options).ok()
            };
            let Some(first) = render(0, 1.) else {
                send(Event::Failed("Could not render this Office document.".into()));
                return;
            };
            let size = (first.width as f32, first.height as f32);
            if !send(Event::Slides(slide_notes(deck.slides()))) {
                return;
            }
            if !send(Event::Pages {
                sizes: vec![size; count],
                more: false,
                relaid: false,
            }) {
                return;
            }
            while let Ok(job) = jobs.recv_blocking() {
                let Job::Page { index, scale } = job else { continue };
                let event = match render(index, scale).and_then(|slide| decode(&slide.bytes)) {
                    Some(image) => Event::Rendered { index, scale, image },
                    None => Event::PageFailed(index),
                };
                if !send(event) {
                    return;
                }
            }
        }
        Format::Sheets => {
            let options = betteroffice_xlsx::OpenOptions::default();
            let mut workbook = match betteroffice_xlsx::Workbook::open_with_options(&bytes, &options) {
                Ok(workbook) => workbook,
                Err(error) => {
                    send(Event::Failed(open_failure(error)));
                    return;
                }
            };
            let Ok(info) = workbook.sheet_info() else {
                send(Event::Failed("This workbook has no visible sheets.".into()));
                return;
            };
            let ids: Vec<betteroffice_xlsx::SheetId> = (0..info.sheet_names.len())
                .filter_map(|index| workbook.sheet_id(&info.sheet_names[index]))
                .collect();
            if ids.is_empty() {
                send(Event::Failed("This workbook has no visible sheets.".into()));
                return;
            }
            let content = ids
                .iter()
                .map(|id| {
                    workbook
                        .sheet_info_for(*id)
                        .map_or((0., 0.), |info| (info.content_width, info.content_height))
                })
                .collect();
            let active = ids.iter().position(|id| *id == info.active_sheet).unwrap_or(0);
            let digit = digit_width(&workbook);
            if !send(Event::Sheets {
                names: info.sheet_names.clone(),
                active,
                content,
            }) {
                return;
            }
            if !send(Event::Layout {
                sheet: active,
                layout: sheet_layout(&workbook, ids[active]),
            }) {
                return;
            }
            while let Ok(first) = jobs.recv_blocking() {
                // Only the newest view matters while scrolling; the other jobs run in order.
                let mut queue = vec![first];
                while let Ok(next) = jobs.try_recv() {
                    queue.push(next);
                }
                let newest = queue.iter().rposition(|job| matches!(job, Job::View { .. }));
                let mut view = None;
                for (at, job) in queue.into_iter().enumerate() {
                    let event = match job {
                        Job::View { .. } if Some(at) == newest => {
                            view = Some(job);
                            continue;
                        }
                        Job::View { .. } | Job::Page { .. } | Job::Bookmark(_) => continue,
                        Job::Resize { sheet, axis, index, delta } => Event::Resized {
                            sheet,
                            content: ids.get(sheet).and_then(|id| resize_track(&mut workbook, *id, axis, index, delta, digit)),
                        },
                        Job::Layout { sheet } => match ids.get(sheet) {
                            Some(id) => Event::Layout { sheet, layout: sheet_layout(&workbook, *id) },
                            None => continue,
                        },
                        Job::Copy { sheet, range } => Event::Copied(
                            info.sheet_ids.get(sheet).and_then(|key| copy_cells(&workbook, key, range)),
                        ),
                        Job::Position { sheet, cell } => {
                            let Some(id) = ids.get(sheet) else { continue };
                            let at = |row: u32, col: u32| {
                                workbook
                                    .cell_scroll_position(*id, betteroffice_xlsx::CellRef::new(row, col))
                                    .ok()
                            };
                            match (at(cell.row, cell.col), at((cell.row + 1).min(sheet::LAST.row), (cell.col + 1).min(sheet::LAST.col))) {
                                (Some(start), Some(next)) => Event::Position { sheet, cell, start, next },
                                _ => continue,
                            }
                        }
                    };
                    if !send(event) {
                        return;
                    }
                }
                let Some(Job::View {
                    sheet,
                    origin,
                    size,
                    scale,
                }) = view
                else {
                    continue;
                };
                let Some(id) = ids.get(sheet) else { continue };
                let target = betteroffice_xlsx::PngTarget::Viewport {
                    sheet: *id,
                    viewport: betteroffice_xlsx::Viewport {
                        x: origin.0,
                        y: origin.1,
                        width: size.0.max(1.),
                        height: size.1.max(1.),
                    },
                };
                let options = betteroffice_xlsx::RenderOptions {
                    scale,
                    ..Default::default()
                };
                let viewport = betteroffice_xlsx::Viewport {
                    x: origin.0,
                    y: origin.1,
                    width: size.0.max(1.),
                    height: size.1.max(1.),
                };
                let grid = workbook
                    .png_display_list_for(*id, &viewport)
                    .map(|(list, _, _)| Tracks {
                        columns: tracks(list.grid.start_col, list.grid.col_indices.as_deref(), &list.grid.col_offsets),
                        rows: tracks(list.grid.start_row, list.grid.row_indices.as_deref(), &list.grid.row_offsets),
                        links: list
                            .hyperlinks
                            .iter()
                            .map(|link| {
                                let range = sheet::Range {
                                    top: link.top,
                                    left: link.left,
                                    bottom: link.bottom,
                                    right: link.right,
                                };
                                (range, link.external_target.clone(), link.location.clone())
                            })
                            .collect(),
                    })
                    .unwrap_or_default();
                let event = match workbook.render_png(target, &options).ok().and_then(|png| decode(&png.bytes)) {
                    Some(image) => Event::View {
                        sheet,
                        origin,
                        image,
                        tracks: grid,
                    },
                    None => Event::ViewFailed { sheet, origin },
                };
                if !send(event) {
                    return;
                }
            }
        }
    }
}

enum Status {
    Loading,
    Failed(String),
    /// An encrypted file's `FilePasswordPrompt`.
    Password { incorrect: bool },
    Ready,
}

pub struct OfficePreview {
    target: Target,
    format: Format,
    status: Status,
    jobs: Option<async_channel::Sender<Job>>,
    sizes: Vec<(f32, f32)>,
    more: bool,
    rendered: HashMap<usize, (f32, Arc<RenderImage>)>,
    /// Word pages' text layers, kept with their pictures.
    words: HashMap<usize, Words>,
    /// The Word pages' column, which takes Select All.
    pages_focus: Option<FocusHandle>,
    in_flight: Option<(usize, f32)>,
    slides: Vec<SlideNote>,
    /// Slides that did not paint.
    failed: std::collections::HashSet<usize>,
    /// The slides' column, which measures each slide with its notes.
    list: ListState,
    /// The slides the list drew this frame and the last.
    drawn: Rc<std::cell::RefCell<(Vec<usize>, Vec<usize>)>>,
    sheets: Vec<String>,
    sheet: usize,
    content: Vec<(f32, f32)>,
    /// The sheet frame last painted: its sheet, origin, picture and tracks.
    view: Option<Frame>,
    /// The frame asked for: its sheet, origin and size.
    view_in_flight: Option<(usize, Point2, Point2)>,
    /// The last frame that could not be drawn, not asked for again.
    view_failed: Option<(usize, Point2, Point2)>,
    grid: Grid,
    grid_focus: Option<FocusHandle>,
    scroll: ScrollHandle,
    viewport: Rc<Cell<Size<Pixels>>>,
    /// A password-protected file's bytes, kept while the prompt is open.
    locked: Option<Arc<Vec<u8>>>,
    prompt: super::PasswordField,
    _events: Option<Task<()>>,
}

impl OfficePreview {
    pub fn new(target: Target, format: Format, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(target, format);
        let reply = fetch::bytes(this.target.resource(false, false), MAX_BYTES, cx);
        this.open(reply, cx);
        this
    }

    fn empty(target: Target, format: Format) -> Self {
        Self {
            target,
            format,
            status: Status::Loading,
            jobs: None,
            sizes: Vec::new(),
            more: false,
            rendered: HashMap::new(),
            words: HashMap::new(),
            pages_focus: None,
            in_flight: None,
            slides: Vec::new(),
            failed: Default::default(),
            list: ListState::new(0, ListAlignment::Top, px(1000.)),
            drawn: Rc::default(),
            sheets: Vec::new(),
            sheet: 0,
            content: Vec::new(),
            view: None,
            view_in_flight: None,
            view_failed: None,
            grid: Grid::default(),
            grid_focus: None,
            scroll: ScrollHandle::new(),
            viewport: Rc::default(),
            locked: None,
            prompt: None,
            _events: None,
        }
    }

    fn open(&mut self, reply: fetch::Reply, cx: &mut Context<Self>) {
        self._events = Some(cx.spawn(async move |this, cx| {
            let bytes = match reply.recv().await {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(error)) => {
                    let message = if error.starts_with("Previews are limited") {
                        "Preview limited to files under 50 MB.".to_owned()
                    } else {
                        error
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.status = Status::Failed(message);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            if super::office_crypto::is_compound(&bytes) {
                let _ = this.update(cx, |this, cx| {
                    this.locked = Some(Arc::new(bytes));
                    this.status = Status::Password { incorrect: false };
                    cx.notify();
                });
                return;
            }
            let _ = this.update(cx, |this, cx| this.start(bytes, cx));
        }));
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(password), Some(locked)) = (super::take_password(&self.prompt, window, cx), self.locked.clone()) else {
            return;
        };
        self.status = Status::Loading;
        self._events = Some(cx.spawn(async move |this, cx| {
            let plain = cx
                .background_executor()
                .spawn(async move { super::office_crypto::decrypt(&locked, Some(&password)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match plain {
                    Ok(bytes) => {
                        this.locked = None;
                        this.start(bytes, cx);
                    }
                    Err(super::office_crypto::Failure::WrongPassword | super::office_crypto::Failure::PasswordRequired) => {
                        this.status = Status::Password { incorrect: true };
                    }
                    Err(failure) => this.status = Status::Failed(failure.message().into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The engine's thread for the package, and its events.
    fn start(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let format = self.format;
        self._events = Some(cx.spawn(async move |this, cx| {
            let (jobs, inbox) = async_channel::unbounded();
            let (events, results) = async_channel::unbounded();
            let spawned = std::thread::Builder::new()
                .name("office-preview".into())
                .spawn(move || serve(format, bytes, inbox, events))
                .is_ok();
            let _ = this.update(cx, |this, cx| {
                this.jobs = Some(jobs);
                if !spawned {
                    this.status = Status::Failed("Could not load the Office viewer.".into());
                }
                cx.notify();
            });
            while let Ok(event) = results.recv().await {
                let alive = this
                    .update(cx, |this, cx| {
                        this.receive(event, cx);
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        }));
    }

    fn receive(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Pages { sizes, more, relaid } => {
                if self.format == Format::Slides && self.list.item_count() != sizes.len() {
                    self.list.reset(sizes.len());
                }
                // The whole document's layout may move the first pages' content: they paint again
                // over their old pictures.
                if relaid {
                    self.words.clear();
                    self.failed.clear();
                    for (scale, _) in self.rendered.values_mut() {
                        *scale = f32::NAN;
                    }
                }
                self.sizes = sizes;
                self.more = more;
                self.status = Status::Ready;
            }
            // A page painted again at another scale keeps its layer, and the selection on it.
            Event::Words { index, words } if !self.words.get(&index).is_some_and(|known| *known.text == words.text) => {
                self.words.insert(
                    index,
                    Words { text: Rc::new(words.text), links: Rc::new(words.links), layer: None },
                );
            }
            Event::Words { .. } => {}
            Event::Target(Some((index, y))) => self.scroll_to_page(index, y),
            Event::Target(None) => {}
            Event::Slides(slides) => self.slides = slides,
            Event::Rendered { index, scale, image } => {
                if self.in_flight == Some((index, scale)) {
                    self.in_flight = None;
                }
                self.failed.remove(&index);
                self.rendered.insert(index, (scale, image));
            }
            Event::PageFailed(index) => {
                if self.in_flight.is_some_and(|(at, _)| at == index) {
                    self.in_flight = None;
                }
                self.failed.insert(index);
            }
            Event::Sheets {
                names,
                active,
                content,
            } => {
                self.sheets = names;
                self.sheet = active;
                self.content = content;
                self.status = Status::Ready;
            }
            Event::View {
                sheet,
                origin,
                image,
                tracks,
            } => {
                if self.view_in_flight.is_some_and(|(s, o, _)| s == sheet && o == origin) {
                    self.view_in_flight = None;
                }
                if sheet == self.sheet {
                    self.view = Some((sheet, origin, image, tracks));
                    self.grid.notice = None;
                }
            }
            Event::ViewFailed { sheet, origin } => {
                if let Some(asked) = self.view_in_flight.filter(|(s, o, _)| *s == sheet && *o == origin) {
                    self.view_in_flight = None;
                    self.view_failed = Some(asked);
                }
                if sheet == self.sheet {
                    self.grid.notice = Some("These cells could not be drawn. Try scrolling to another area.");
                }
            }
            Event::Layout { sheet, layout } if sheet == self.sheet => {
                if !self.grid.placed {
                    self.grid.placed = true;
                    let (x, y) = layout.initial;
                    let pane = self.viewport.get();
                    self.grid.reach = (x + f32::from(pane.width), y + f32::from(pane.height));
                    self.scroll.set_offset(point(px(-x.max(0.)), px(-y.max(0.))));
                }
                self.grid.layout = layout;
                if let Some(target) = self.grid.target.take() {
                    self.grid.selection = sheet_grid::at(target, &self.grid.layout.merges);
                    self.reveal();
                }
            }
            Event::Layout { .. } => {}
            Event::Copied(Some(text)) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Event::Copied(None) => self.grid.notice = Some("The selected cells could not be copied."),
            Event::Resized { sheet, content } => {
                self.grid.resize_pending = false;
                match content {
                    Some(size) => {
                        if let Some(slot) = self.content.get_mut(sheet) {
                            *slot = size;
                        }
                        if sheet == self.sheet {
                            self.view = None;
                            self.view_failed = None;
                        }
                    }
                    None => self.grid.notice = Some("This row or column could not be resized."),
                }
            }
            Event::Position { sheet, cell, start, next } => {
                if sheet == self.sheet && cell == self.grid.selection.focus {
                    self.scrolled_to(cell, start, next);
                }
            }
            Event::Failed(message) => self.status = Status::Failed(message),
        }
    }

    /// `OfficePages`'s fit: the pane's width less 48px, never past the page's own size.
    fn scale_for(&self, page: (f32, f32)) -> f32 {
        let width = f32::from(self.viewport.get().width);
        ((width - SIDES).max(0.) / page.0.max(1.)).min(1.)
    }

    fn offsets(&self) -> Vec<f32> {
        let mut offsets = vec![PAD_Y];
        for size in &self.sizes {
            let last = offsets.last().copied().unwrap_or(PAD_Y);
            offsets.push(last + size.1 * self.scale_for(*size) + GAP);
        }
        offsets
    }

    fn request(&mut self, visible: &[usize], window: &Window) {
        if self.in_flight.is_some() {
            return;
        }
        let device = window.scale_factor();
        let wanted = visible.iter().copied().filter(|index| !self.failed.contains(index)).find_map(|index| {
            let scale = (self.scale_for(*self.sizes.get(index)?) * device * 4.).ceil() / 4.;
            self.rendered
                .get(&index)
                .is_none_or(|(at, _)| *at != scale)
                .then_some((index, scale))
        });
        let Some((index, scale)) = wanted else { return };
        if let Some(jobs) = &self.jobs
            && jobs.try_send(Job::Page { index, scale }).is_ok()
        {
            self.in_flight = Some((index, scale));
        }
        if self.rendered.len() > KEPT {
            let near: std::collections::HashSet<usize> = visible.iter().copied().collect();
            self.rendered.retain(|page, _| near.contains(page));
            self.words.retain(|page, _| near.contains(page));
        }
    }

    fn details(&self) -> String {
        let count = self.sizes.len();
        let fit = crate::i18n::t("Fit to width");
        match self.format {
            Format::Word if self.more => {
                format!("{} · {fit}", crate::i18n::t_with("{count}+ pages", &[("count", &count.to_string())]))
            }
            Format::Word => format!("{} · {fit}", plural(count, "page", "pages")),
            Format::Slides => format!("{} · {fit}", plural(count, "slide", "slides")),
            Format::Sheets => plural(self.sheets.len(), "sheet", "sheets"),
        }
    }

    /// `OfficePages`' current slide: the first whose box ends more than 24px into the view, or
    /// the last once the column is scrolled to its end.
    fn current_slide(&self) -> usize {
        let count = self.sizes.len();
        if count == 0 {
            return 0;
        }
        if self.list.is_scrolled_to_end() == Some(true) && self.list.max_offset_for_scrollbar().y > px(0.) {
            return count - 1;
        }
        let top = self.list.logical_scroll_top();
        let index = top.item_ix.min(count - 1);
        let (_, height) = self.slide_box(index);
        let bottom = slide_pad(index) + height - f32::from(top.offset_in_item);
        if bottom > 24. { index } else { (index + 1).min(count - 1) }
    }

    /// A slide's box at the pane's fit.
    fn slide_box(&self, index: usize) -> (f32, f32) {
        let size = self.sizes.get(index).copied().unwrap_or((1., 1.));
        let scale = self.scale_for(size);
        (size.0 * scale, size.1 * scale)
    }

    fn show_slide(&mut self, index: usize, cx: &mut Context<Self>) {
        // `scrollTo(row.offsetTop - 24)`: the 24px above the slide's box.
        let previous = index.checked_sub(1).and_then(|at| Some((at, self.list.bounds_for_item(at)?)));
        let offset = match previous {
            Some((at, bounds)) => ListOffset {
                item_ix: at,
                offset_in_item: (bounds.size.height - px(24. - slide_pad(index))).max(px(0.)),
            },
            None => ListOffset { item_ix: index, offset_in_item: px(0.) },
        };
        self.list.scroll_to(offset);
        cx.notify();
    }

    fn render_slides(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let count = self.sizes.len();
        if self.list.item_count() != count {
            self.list.reset(count);
        }
        let last = {
            let mut drawn = self.drawn.borrow_mut();
            let frame = std::mem::take(&mut drawn.0);
            drawn.1 = frame.clone();
            frame
        };
        if f32::from(self.viewport.get().width) > 0. {
            self.request(&last, window);
        }
        let current = self.current_slide();
        let watch = self.watch(cx);
        let view = cx.entity().downgrade();
        let notify = view.clone();
        self.list.set_scroll_handler(move |_, window, cx| {
            let view = notify.clone();
            window.defer(cx, move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.notify());
            });
        });
        let drawn = self.drawn.clone();
        let asked = Rc::new(Cell::new(false));
        let column = list(self.list.clone(), move |index, window, cx| {
            let Some(view) = view.upgrade() else {
                return div().into_any_element();
            };
            {
                let mut frame = drawn.borrow_mut();
                frame.0.push(index);
                // A slide the last frame did not draw asks for its picture on the next.
                if !frame.1.contains(&index) && !asked.replace(true) {
                    let view = view.downgrade();
                    window.defer(cx, move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
            }
            let this = view.read(cx);
            this.slide_row(index, count, cx)
        })
        .flex_1()
        .min_h_0()
        .size_full();
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                h_flex()
                    .h(px(28.))
                    .mb_3()
                    .flex_none()
                    .px_3()
                    .gap_2()
                    .child(
                        action("slide-previous", Lucide::ChevronLeft, "Previous slide", None, current > 0, cx)
                            .when(current > 0, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| this.show_slide(current - 1, cx)))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .tw_xs()
                            .child(crate::i18n::t_with(
                                "Slide {page} of {count}",
                                &[("page", &(current + 1).to_string()), ("count", &count.to_string())],
                            )),
                    )
                    .child(
                        action("slide-next", Lucide::ChevronRight, "Next slide", None, current + 1 < count, cx)
                            .when(current + 1 < count, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| this.show_slide(current + 1, cx)))
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .bg(theme.background.blend(theme.muted.opacity(0.6)))
                    .debug_selector(|| "Office pages".into())
                    .child(watch)
                    .child(column)
                    .child(crate::ui::widgets::scrollbar("office-scrollbar", &self.list, cx)),
            )
            .into_any_element()
    }

    /// One slide of `OfficePages`: its box with the hidden veil or the failure, then its footer.
    fn slide_row(&self, index: usize, count: usize, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (w, h) = self.slide_box(index);
        let note = self.slides.get(index).cloned().unwrap_or_default();
        let failed = self.failed.contains(&index);
        let page = div()
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .bg(white())
            .shadow_md()
            .debug_selector(move || format!("Office page {}", index + 1))
            .when_some(self.rendered.get(&index), |d, (_, image)| {
                d.child(img(image.clone()).size_full().object_fit(ObjectFit::Fill))
            })
            .when(note.hidden, |d| d.child(div().absolute().inset_0().bg(white().opacity(0.5))))
            .when(failed, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_4()
                        .bg(theme.background.opacity(0.8))
                        .tw_xs()
                        .text_color(theme.foreground)
                        .child(crate::i18n::t_jsx("This slide could not be drawn.")),
                )
            });
        let footer = (note.hidden || note.notes.is_some()).then(|| {
            v_flex()
                .w_full()
                .gap_1()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .when(note.hidden, |d| d.child(div().child(crate::i18n::t_jsx("Hidden slide"))))
                .when_some(note.notes.clone(), |d, notes| {
                    d.child(
                        div()
                            .w_full()
                            .debug_selector(|| "Speaker notes".into())
                            .child(gpui_kit::base::SelectableText::new(("slide-notes", index), notes)),
                    )
                })
        });
        div()
            .w_full()
            .flex()
            .justify_center()
            .pt(px(slide_pad(index)))
            .when(index + 1 == count, |d| d.pb(px(PAD_Y)))
            .child(
                v_flex()
                    .flex_none()
                    .w(px(w))
                    .gap_3()
                    .child(page)
                    .children(footer),
            )
            .into_any_element()
    }

    fn render_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.format == Format::Slides {
            return self.render_slides(window, cx);
        }
        let theme = cx.theme().clone();
        let offsets = self.offsets();
        let count = self.sizes.len();
        let top = -f32::from(self.scroll.offset().y);
        let height = f32::from(self.viewport.get().height);
        let visible: Vec<usize> = (0..count)
            .filter(|&index| offsets[index + 1] >= top - height && offsets[index] <= top + height * 2.)
            .collect();
        if f32::from(self.viewport.get().width) > 0. {
            self.request(&visible, window);
        }
        let width = f32::from(self.viewport.get().width);
        for index in &visible {
            if let Some(words) = self.words.get_mut(index)
                && words.layer.is_none()
            {
                words.layer = Some(super::text_layer::Layer::new(window, cx));
            }
        }
        let view = cx.entity().downgrade();
        let follow = |link: super::word::WordLink| -> super::text_layer::Follow {
            let view = view.clone();
            Rc::new(move |_, cx| {
                let _ = view.update(cx, |this, cx| this.follow(&link, cx));
            })
        };
        let selection = theme.primary.opacity(0.3);
        let pages: Vec<AnyElement> = visible
            .iter()
            .map(|&index| {
                let size = self.sizes[index];
                let scale = self.scale_for(size);
                let (w, h) = (size.0 * scale, size.1 * scale);
                let words = self.words.get(&index);
                let layer = words.and_then(|words| {
                    Some(super::text_layer::TextLayer {
                        id: ("word-text", index).into(),
                        layer: words.layer.clone()?,
                        text: words.text.clone(),
                        order: index as u64,
                        color: selection,
                        links: words
                            .links
                            .iter()
                            .filter_map(|link| Some((link.rect, follow(link.link.clone()?))))
                            .collect(),
                    })
                });
                // `SharedTooltipTrigger`: a titled span names itself on hover.
                let tips = words.into_iter().flat_map(|words| words.links.iter().enumerate()).filter_map(|(at, link)| {
                    let title = link.title.clone()?;
                    let [x0, y0, x1, y1] = link.rect;
                    Some(
                        div()
                            .id(SharedString::from(format!("word-link-{index}-{at}")))
                            .absolute()
                            .left(px(x0 * w))
                            .top(px(y0 * h))
                            .w(px((x1 - x0) * w))
                            .h(px((y1 - y0) * h))
                            .tooltip(crate::ui::widgets::tip(title)),
                    )
                });
                div()
                    .absolute()
                    .top(px(offsets[index]))
                    .left(px(((width - w) / 2.).max(0.)))
                    .w(px(w))
                    .h(px(h))
                    .bg(white())
                    .shadow_md()
                    .debug_selector(move || format!("Office page {}", index + 1))
                    .when_some(self.rendered.get(&index), |d, (_, image)| {
                        d.child(img(image.clone()).size_full().object_fit(ObjectFit::Fill))
                    })
                    .children(layer)
                    .children(tips)
                    .into_any_element()
            })
            .collect();
        let total = offsets.last().copied().unwrap_or(PAD_Y) - GAP + PAD_Y;
        let watch = self.watch(cx);
        let focus = self.pages_focus.get_or_insert_with(|| cx.focus_handle()).clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .bg(theme.background.blend(theme.muted.opacity(0.6)))
                    .child(watch)
                    .child(
                        div()
                            .id("office-pages")
                            .size_full()
                            .track_focus(&focus)
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            // `selectRenderedContentOnSelectAll`: the text of the pages drawn.
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                let keys = &event.keystroke;
                                if keys.modifiers.secondary(cx) && !keys.modifiers.alt && keys.key == "a" {
                                    cx.stop_propagation();
                                    for words in this.words.values() {
                                        if let Some(layer) = &words.layer {
                                            layer.select_all(&words.text, cx);
                                        }
                                    }
                                    window.refresh();
                                }
                            }))
                            .child(div().relative().w_full().h(px(total)).children(pages)),
                    )
                    .child(crate::ui::widgets::scrollbar("office-scrollbar", &self.scroll, cx)),
            )
            .into_any_element()
    }

    /// Where a Word link leads: the browser, or a bookmark's place in the pages.
    fn follow(&mut self, link: &super::word::WordLink, cx: &mut Context<Self>) {
        match link {
            super::word::WordLink::External(url) => cx.open_url(url),
            super::word::WordLink::Internal(name) => {
                if let Some(jobs) = &self.jobs {
                    let _ = jobs.try_send(Job::Bookmark(name.clone()));
                }
            }
        }
    }

    /// `scrollRef`: a page's top, `y` page pixels down it, 24px below the view's top.
    fn scroll_to_page(&mut self, index: usize, y: f32) {
        let offsets = self.offsets();
        let (Some(top), Some(size)) = (offsets.get(index), self.sizes.get(index)) else { return };
        let total = offsets.last().copied().unwrap_or(PAD_Y) - GAP + PAD_Y;
        let room = (total - f32::from(self.viewport.get().height)).max(0.);
        let to = (top + y * self.scale_for(*size) - 24.).clamp(0., room);
        self.scroll.set_offset(point(px(0.), px(-to)));
    }

    fn watch(&self, cx: &Context<Self>) -> AnyElement {
        let viewport = self.viewport.clone();
        let view = cx.entity().downgrade();
        canvas(
            move |bounds, window, cx| {
                if viewport.replace(bounds.size) != bounds.size {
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
        .into_any_element()
    }

    /// `show`: another sheet, its grid starting over at A1 or at the cell a link named.
    fn select_sheet(&mut self, index: usize, target: Option<sheet::Addr>, cx: &mut Context<Self>) {
        if self.sheet == index {
            if let Some(cell) = target {
                self.grid.selection = sheet_grid::at(cell, &self.grid.layout.merges);
                self.reveal();
            }
            cx.notify();
            return;
        }
        self.sheet = index;
        self.view = None;
        self.view_failed = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.grid = Grid {
            target,
            bounds: self.grid.bounds.clone(),
            ..Grid::default()
        };
        if let Some(jobs) = &self.jobs {
            let _ = jobs.try_send(Job::Layout { sheet: index });
        }
        cx.notify();
    }

    /// The selection, grown over merged cells.
    fn selected(&self) -> sheet::Range {
        sheet::cover_merges(sheet::normalize(self.grid.selection), &self.grid.layout.merges)
    }

    /// `copy`: the selection up to the used cells, as the cells show.
    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let used = self.grid.layout.used;
        let selected = self.selected();
        let clipped = sheet::Range {
            bottom: selected.bottom.min(selected.top.max(used.map_or(0, |u| u.bottom))),
            right: selected.right.min(selected.left.max(used.map_or(0, |u| u.right))),
            ..selected
        };
        if clipped.cells() > 200_000 {
            self.grid.notice = Some("Select fewer than 200,000 cells to copy.");
            cx.notify();
            return;
        }
        if let Some(jobs) = &self.jobs {
            let _ = jobs.try_send(Job::Copy { sheet: self.sheet, range: clipped });
        }
    }

    /// `reveal`: scrolls the focused cell into view once the worker says where it is.
    fn reveal(&self) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.try_send(Job::Position { sheet: self.sheet, cell: self.grid.selection.focus });
        }
    }

    /// The frame on show for the current sheet: its tracks moved to the current scroll, where its
    /// frozen panes end, and how far it moved since it was painted.
    fn shown_tracks(&self) -> Option<(Tracks, Point2, Point2)> {
        let (_, origin, _, tracks) = self.view.as_ref().filter(|(sheet, ..)| *sheet == self.sheet)?;
        let scroll = (-f32::from(self.scroll.offset().x), -f32::from(self.scroll.offset().y));
        let shift = (origin.0 - scroll.0, origin.1 - scroll.1);
        let frozen = self.grid.layout.frozen;
        let panes = sheet_grid::frozen_size(tracks, frozen);
        Some((sheet_grid::shift_tracks(tracks, frozen, panes, shift), panes, shift))
    }

    /// `reveal`'s scroll: a frozen row or column stays where it is; the others come into the part
    /// of the view past the panes.
    fn scrolled_to(&mut self, cell: sheet::Addr, start: Point2, next: Point2) {
        let pane = self.viewport.get();
        let (left, top) = (-f32::from(self.scroll.offset().x), -f32::from(self.scroll.offset().y));
        let (width, height) = (f32::from(pane.width), f32::from(pane.height));
        let panes = self.shown_tracks().map_or((0., 0.), |(_, panes, _)| panes);
        let frozen = self.grid.layout.frozen;
        let x = if cell.col < frozen.cols { left } else { sheet_grid::place(start.0, next.0, left, width - HEADER_WIDTH - panes.0) };
        let y = if cell.row < frozen.rows { top } else { sheet_grid::place(start.1, next.1, top, height - HEADER_HEIGHT - panes.1) };
        self.grid.reach = (self.grid.reach.0.max(x + width), self.grid.reach.1.max(y + height));
        self.scroll.set_offset(point(px(-x.max(0.)), px(-y.max(0.))));
    }

    fn select(&mut self, next: sheet::Selection, cx: &mut Context<Self>) {
        if self.grid.selection != next {
            self.grid.selection = next;
            cx.notify();
        }
    }

    /// A window position from the cells' corner, negative over the headers.
    fn grid_point(&self, position: Point<Pixels>) -> Point2 {
        let bounds = self.grid.bounds.get();
        (
            f32::from(position.x - bounds.origin.x) - HEADER_WIDTH,
            f32::from(position.y - bounds.origin.y) - HEADER_HEIGHT,
        )
    }

    /// The frame's cell under a window position, the frame having moved since it was painted.
    fn grid_hit(&self, position: Point<Pixels>) -> Option<sheet_grid::Hit> {
        let (tracks, panes, shift) = self.shown_tracks()?;
        let bounds = self.grid.bounds.get();
        let size = (
            (f32::from(bounds.size.width) - HEADER_WIDTH).max(0.),
            (f32::from(bounds.size.height) - HEADER_HEIGHT).max(0.),
        );
        let (x, y) = self.grid_point(position);
        sheet_grid::hit_shifted(&tracks, x, y, size, panes, shift)
    }

    /// The header edge under a window position, while no resize is under way.
    fn resize_at(&self, position: Point<Pixels>) -> Option<Resizing> {
        if self.grid.resize_pending || self.grid.resizing.is_some() {
            return None;
        }
        let (tracks, ..) = self.shown_tracks()?;
        let (x, y) = self.grid_point(position);
        let (axis, index, edge) = sheet_grid::resize_hit(&tracks, x, y)?;
        let start = f32::from(if axis == sheet_grid::Axis::Column { position.x } else { position.y });
        Some(Resizing { axis, index, start, edge, delta: 0. })
    }

    fn grid_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = &self.grid_focus {
            window.focus(focus, cx);
        }
        if self.grid.resizing.is_some() || self.grid.resize_pending {
            return;
        }
        if let Some(resizing) = self.resize_at(event.position) {
            self.grid.resizing = Some(resizing);
            cx.notify();
            return;
        }
        let Some(found) = self.grid_hit(event.position) else { return };
        let (next, drag) = sheet_grid::press(&found, event.modifiers.shift, self.grid.selection, &self.grid.layout.merges);
        self.grid.drag = Some(drag);
        self.grid.selection = next;
        cx.notify();
    }

    fn grid_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(resizing) = &mut self.grid.resizing {
            let at = f32::from(if resizing.axis == sheet_grid::Axis::Column { position.x } else { position.y });
            let delta = (at - resizing.start).round();
            if delta != resizing.delta {
                resizing.delta = delta;
                cx.notify();
            }
            return;
        }
        let Some(drag) = self.grid.drag else { return };
        if let Some(found) = self.grid_hit(position)
            && let Some(next) = sheet_grid::drag_to(drag, &found, self.grid.selection)
        {
            self.select(next, cx);
        }
    }

    fn grid_up(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(resizing) = self.grid.resizing.take() {
            cx.notify();
            if resizing.delta == 0. {
                return;
            }
            self.grid.resize_pending = true;
            self.grid.notice = Some("Resizing preview...");
            if let Some(jobs) = &self.jobs {
                let _ = jobs.try_send(Job::Resize {
                    sheet: self.sheet,
                    axis: resizing.axis,
                    index: resizing.index,
                    delta: resizing.delta,
                });
            }
            return;
        }
        let Some(drag) = self.grid.drag.take() else { return };
        cx.notify();
        let (Some(pressed), Some(found)) = (drag.pressed, self.grid_hit(position)) else { return };
        if found.cell != pressed {
            return;
        }
        let cell = sheet_grid::at(found.cell, &self.grid.layout.merges).anchor;
        let Some((_, _, _, tracks)) = self.view.as_ref() else { return };
        let name = self.sheets.get(self.sheet).cloned().unwrap_or_default();
        match sheet_grid::link_at(tracks, cell, &name) {
            Some(sheet_grid::Follow::Web(url)) => super::open_external(&url, cx),
            Some(sheet_grid::Follow::Cell(target, at)) if !target.eq_ignore_ascii_case(&name) => {
                if let Some(index) = self.sheets.iter().position(|sheet| sheet.eq_ignore_ascii_case(&target)) {
                    self.select_sheet(index, Some(at), cx);
                }
            }
            Some(sheet_grid::Follow::Cell(_, at)) => {
                self.grid.selection = sheet_grid::at(at, &self.grid.layout.merges);
                self.reveal();
            }
            None => {}
        }
    }

    fn grid_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        // Escape ends a resize, and a held Escape repeats without closing what holds the sheet.
        if keys.key == "escape" && (self.grid.resizing.is_some() || event.is_held) {
            cx.stop_propagation();
            if self.grid.resizing.take().is_some() {
                cx.notify();
            }
            return;
        }
        let command = keys.modifiers.secondary(cx);
        if keys.modifiers.alt || keys.key == "tab" {
            return;
        }
        let used = self.grid.layout.used;
        let focus = self.grid.selection.focus;
        let pane = f32::from(self.viewport.get().height);
        let limits = sheet::Limits {
            rows: (used.map_or(0, |u| u.bottom) + 1).max(focus.row + 1),
            cols: (used.map_or(0, |u| u.right) + 1).max(focus.col + 1),
            rows_per_page: (((pane - HEADER_HEIGHT) / 20.).floor() as u32).max(1),
        };
        let Some(next) = sheet::key_move(self.grid.selection, &keys.key, keys.modifiers.shift, command, limits) else {
            return;
        };
        cx.stop_propagation();
        let merges = &self.grid.layout.merges;
        let settled = sheet::settle_merges(self.grid.selection, next, merges);
        self.grid.selection = sheet::skip_hidden(focus, settled, &self.grid.layout.hidden, merges);
        self.reveal();
        cx.notify();
    }

    fn render_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let content = self.content.get(self.sheet).copied().unwrap_or((0., 0.));
        let pane = self.viewport.get();
        let scroll = (
            -f32::from(self.scroll.offset().x),
            -f32::from(self.scroll.offset().y),
        );
        let size = (
            (f32::from(pane.width) - HEADER_WIDTH).max(0.),
            (f32::from(pane.height) - HEADER_HEIGHT).max(0.),
        );
        let shown = self
            .view
            .as_ref()
            .filter(|(sheet, ..)| *sheet == self.sheet)
            .map(|(_, at, image, tracks)| (*at, image.clone(), tracks.clone()));
        let current = shown.as_ref().is_some_and(|(at, ..)| *at == scroll);
        let asked = (self.sheet, scroll, size);
        if size.0 > 0. && !current && self.view_in_flight.is_none() && self.view_failed != Some(asked)
            && let Some(jobs) = &self.jobs
            && jobs
                .try_send(Job::View {
                    sheet: self.sheet,
                    origin: scroll,
                    size,
                    scale: window.scale_factor(),
                })
                .is_ok()
        {
            self.view_in_flight = Some(asked);
        }
        if self.grid_focus.is_none() {
            self.grid_focus = Some(cx.focus_handle());
        }
        let focus = self.grid_focus.clone().expect("made above");
        let watch = self.watch(cx);
        let bounds = self.grid.bounds.clone();
        let place = canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
            .absolute()
            .size_full();
        let tabs = h_flex()
            .id("sheet-tabs")
            .debug_selector(|| "Sheets".into())
            .h(px(36.))
            .flex_none()
            .gap_1()
            .overflow_x_scroll()
            .border_t_1()
            .border_color(theme.border)
            .px_2()
            .children(self.sheets.iter().enumerate().map(|(index, name)| {
                let selected = index == self.sheet;
                let accent = theme.accent;
                div()
                    .id(("sheet-tab", index))
                    .h(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .rounded(px(6.))
                    .tw_xs()
                    .cursor_pointer()
                    .text_color(if selected { theme.foreground } else { theme.muted_foreground })
                    .when(selected, |d| d.bg(accent))
                    .hover(move |s| s.bg(accent))
                    .child(name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.select_sheet(index, None, cx)))
            }));
        let colours = sheet_grid::colours();
        let scale = window.scale_factor().max(0.1);
        let selected = self.selected();
        let anchor = self.grid.selection.anchor;
        let active = sheet::cover_merges(
            sheet::Range { top: anchor.row, left: anchor.col, bottom: anchor.row, right: anchor.col },
            &self.grid.layout.merges,
        );
        let frozen = self.grid.layout.frozen;
        let edges = self.grid.resizing.is_none() && !self.grid.resize_pending;
        let frame = shown.map(|((x, y), image, tracks)| {
            // The frame was painted at `(x, y)`; the cells past its frozen panes move with the
            // scroll until the next arrives.
            let shift = (x - scroll.0, y - scroll.1);
            let panes = sheet_grid::frozen_size(&tracks, frozen);
            let tracks = sheet_grid::shift_tracks(&tracks, frozen, panes, shift);
            let image_size = image.size(0);
            let (w, h) = (image_size.width.0 as f32 / scale, image_size.height.0 as f32 / scale);
            let part = |left: f32, top: f32, right: f32, bottom: f32, at: Point2| {
                div()
                    .absolute()
                    .left(px(HEADER_WIDTH + left))
                    .top(px(HEADER_HEIGHT + top))
                    .w(px(right - left))
                    .h(px(bottom - top))
                    .overflow_hidden()
                    .child(img(image.clone()).absolute().left(px(at.0 - left)).top(px(at.1 - top)).w(px(w)).h(px(h)))
            };
            let mut cells = Vec::new();
            if shift == (0., 0.) {
                cells.push(part(0., 0., w.max(size.0), h.max(size.1), (0., 0.)));
            } else {
                // `paintCells`: each side splits at the frozen panes, and a shifted frame's frozen
                // pixels never enter a scrolling pane.
                let bands = |pane: f32, extent: f32, by: f32| [(0., pane.min(extent), 0.), (pane, extent, by)];
                for (top, bottom, dy) in bands(panes.1, size.1, shift.1) {
                    for (left, right, dx) in bands(panes.0, size.0, shift.0) {
                        let (left, top) = (left.max(left + dx), top.max(top + dy));
                        if left < right && top < bottom {
                            cells.push(part(left, top, right, bottom, (dx, dy)));
                        }
                    }
                }
            }
            let marks = sheet_grid::selection_marks(&tracks, selected, active, (0., 0.));
            let live = |(_, start, end): &&(u32, f32, f32)| *end > 0. && end - start > 0.;
            let column_edges = tracks.columns.iter().filter(live).filter(|_| edges).map(|(_, _, end)| {
                div().absolute().left(px(HEADER_WIDTH + end - 4.)).top_0().w(px(9.)).h(px(HEADER_HEIGHT)).cursor(CursorStyle::ResizeColumn)
            });
            let row_edges = tracks.rows.iter().filter(live).filter(|_| edges).map(|(_, _, end)| {
                div().absolute().left_0().top(px(HEADER_HEIGHT + end - 4.)).w(px(HEADER_WIDTH)).h(px(9.)).cursor(CursorStyle::ResizeRow)
            });
            let columns = tracks.columns.iter().map(|(index, start, end)| {
                let on = *index >= selected.left && *index <= selected.right;
                div()
                    .absolute()
                    .left(px(HEADER_WIDTH + start))
                    .top_0()
                    .w(px(end - start))
                    .h(px(HEADER_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .border_r_1()
                    .border_color(colours.line)
                    .text_size(px(11.))
                    .text_color(if on { colours.selected_label } else { colours.label })
                    .when(on, |d| d.bg(colours.selected_header).border_b_2().border_color(colours.accent))
                    .child(super::table::column_label(*index as usize))
                    .into_any_element()
            });
            let rows = tracks.rows.iter().map(|(index, start, end)| {
                let on = *index >= selected.top && *index <= selected.bottom;
                div()
                    .absolute()
                    .left_0()
                    .top(px(HEADER_HEIGHT + start))
                    .w(px(HEADER_WIDTH))
                    .h(px(end - start))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .border_b_1()
                    .border_color(colours.line)
                    .text_size(px(11.))
                    .text_color(if on { colours.selected_label } else { colours.label })
                    .when(on, |d| d.bg(colours.selected_header).border_r_2().border_color(colours.accent))
                    .when(end - start >= 9., |d| d.child((index + 1).to_string()))
                    .into_any_element()
            });
            let columns: Vec<AnyElement> = columns.chain(column_edges.map(IntoElement::into_any_element)).collect();
            let rows: Vec<AnyElement> = rows.chain(row_edges.map(IntoElement::into_any_element)).collect();
            (cells, marks, columns, rows)
        });
        let (cells, marks, columns, rows) = frame.unwrap_or_default();
        let reach = self.grid.reach;
        let dragging = self.grid.drag.is_some() || self.grid.resizing.is_some();
        // The edge being dragged: Excel's green dashed line across the whole grid, headers too.
        let guide = self.grid.resizing.map(|resizing| {
            let color = colours.accent;
            let at = resizing.edge + resizing.delta;
            let column = resizing.axis == sheet_grid::Axis::Column;
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let length = if column { bounds.size.height } else { bounds.size.width };
                    let mut from = px(0.);
                    while from < length {
                        let dash = px(4.).min(length - from);
                        let rect = if column {
                            Bounds::new(point(bounds.origin.x + px(HEADER_WIDTH + at - 0.5), bounds.origin.y + from), gpui_kit::size(px(1.), dash))
                        } else {
                            Bounds::new(point(bounds.origin.x + from, bounds.origin.y + px(HEADER_HEIGHT + at - 0.5)), gpui_kit::size(dash, px(1.)))
                        };
                        window.paint_quad(fill(rect, color));
                        from += px(7.);
                    }
                },
            )
            .absolute()
            .size_full()
        });
        let resize_cursor = self.grid.resizing.map(|resizing| {
            div().absolute().inset_0().cursor(if resizing.axis == sheet_grid::Axis::Column {
                CursorStyle::ResizeColumn
            } else {
                CursorStyle::ResizeRow
            })
        });
        let view = cx.entity().downgrade();
        // A drag keeps following the pointer outside the grid until the button comes up.
        let follow = dragging.then(|| {
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = view.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase.bubble() {
                            let _ = moved.update(cx, |this, cx| this.grid_move(event.position, cx));
                        }
                    });
                    let released = view.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase.bubble() && event.button == MouseButton::Left {
                            let _ = released.update(cx, |this, cx| this.grid_up(event.position, cx));
                        }
                    });
                },
            )
            .absolute()
            .size_full()
        });
        let notice = self.grid.notice.map(|message| {
            div()
                .absolute()
                .left_3()
                .right_3()
                .bottom_3()
                .rounded(px(6.))
                .bg(theme.background)
                .p_2()
                .tw_xs()
                .text_color(theme.foreground)
                .shadow_md()
                .child(crate::i18n::t(message))
        });
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                div()
                    .id("sheet-area")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(white())
                    .track_focus(&focus)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.grid_key(event, cx)))
                    .on_action(cx.listener(|this, _: &gpui_kit::base::input::Copy, _, cx| this.copy_selection(cx)))
                    .child(watch)
                    .child(place)
                    .children(cells)
                    .child(
                        div()
                            .absolute()
                            .left(px(HEADER_WIDTH))
                            .top(px(HEADER_HEIGHT))
                            .right_0()
                            .bottom_0()
                            .overflow_hidden()
                            .child(div().relative().size_full().children(marks)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(HEADER_WIDTH))
                            .right_0()
                            .h(px(HEADER_HEIGHT))
                            .overflow_hidden()
                            .bg(colours.header)
                            .border_b_1()
                            .border_color(colours.edge)
                            .child(div().relative().size_full().ml(px(-HEADER_WIDTH)).children(columns)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(HEADER_HEIGHT))
                            .bottom_0()
                            .w(px(HEADER_WIDTH))
                            .overflow_hidden()
                            .bg(colours.header)
                            .border_r_1()
                            .border_color(colours.edge)
                            .child(div().relative().size_full().mt(px(-HEADER_HEIGHT)).children(rows)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w(px(HEADER_WIDTH))
                            .h(px(HEADER_HEIGHT))
                            .bg(colours.header)
                            .border_r_1()
                            .border_b_1()
                            .border_color(colours.edge)
                            .child(corner(colours.corner)),
                    )
                    .child(
                        div()
                            .id("sheet-grid")
                            .debug_selector(|| "Sheet".into())
                            .absolute()
                            .inset_0()
                            .overflow_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, window, cx| this.grid_down(event, window, cx)),
                            )
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseUpEvent, _, cx| this.grid_up(event.position, cx)),
                            )
                            .child(
                                div()
                                    .w(px(content.0.max(size.0).max(reach.0) + HEADER_WIDTH))
                                    .h(px(content.1.max(size.1).max(reach.1) + HEADER_HEIGHT)),
                            ),
                    )
                    .children(guide)
                    .children(resize_cursor)
                    .children(follow)
                    .children(notice)
                    .child(crate::ui::widgets::scrollbar("sheet-scrollbar", &self.scroll, cx)),
            )
            .child(tabs)
            .into_any_element()
    }
}

/// Excel's select-all corner: a small triangle pointing at the cells.
fn corner(color: Hsla) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let right = bounds.origin.x + bounds.size.width - px(4.);
            let bottom = bounds.origin.y + bounds.size.height - px(4.);
            let mut path = gpui_kit::PathBuilder::fill();
            path.move_to(point(right, bottom - px(8.)));
            path.line_to(point(right, bottom));
            path.line_to(point(right - px(8.), bottom));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .size_full()
    .into_any_element()
}

/// `py-6` above the first slide, `gap-4` above the others.
fn slide_pad(index: usize) -> f32 {
    if index == 0 { PAD_Y } else { GAP }
}

/// `{count, plural, one {{count} page} other {{count} pages}}` and its slide and sheet forms.
fn plural(count: usize, one: &str, other: &str) -> String {
    crate::i18n::t_with(
        &format!("{{count, plural, one {{{{count}} {one}}} other {{{{count}} {other}}}}}"),
        &[("count", &count.to_string())],
    )
}

impl Render for OfficePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.status {
            Status::Loading => return loading(cx),
            Status::Password { incorrect } => {
                let incorrect = *incorrect;
                let input = super::password_input(&mut self.prompt, Self::unlock, window, cx);
                return super::password_prompt(
                    &input,
                    incorrect,
                    cx.listener(|this, _: &ClickEvent, window, cx| this.unlock(window, cx)),
                    cx,
                );
            }
            Status::Failed(error) => {
                return unsupported(
                    "",
                    Some(crate::i18n::t_with(
                        "{error} Save it or open it in another app.",
                        &[("error", &crate::i18n::t(error))],
                    )),
                    cx,
                );
            }
            Status::Ready => {}
        }
        let details = self.details();
        let body = match self.format {
            Format::Sheets => self.render_sheet(window, cx),
            _ => self.render_pages(window, cx),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                h_flex()
                    .h(px(28.))
                    .mb_3()
                    .flex_none()
                    .px_3()
                    .gap_2()
                    .tw_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(details),
            )
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, Format, Job, serve};

    /// The worker's events until it has painted, laid out every page and failed or finished.
    fn events(format: Format, bytes: Vec<u8>, jobs: Vec<Job>) -> Vec<Event> {
        let (send_jobs, inbox) = async_channel::unbounded();
        for job in jobs {
            send_jobs.try_send(job).unwrap();
        }
        let (events, results) = async_channel::unbounded();
        let worker = std::thread::spawn(move || serve(format, bytes, inbox, events));
        let mut out = Vec::new();
        let done = |out: &[Event]| {
            out.iter().any(|e| matches!(e, Event::Failed(_)))
                || (out.iter().any(|e| matches!(e, Event::Rendered { .. } | Event::View { .. }))
                    && out.iter().any(|e| matches!(e, Event::Pages { more: false, .. } | Event::Sheets { .. })))
        };
        while let Ok(event) = results.recv_blocking() {
            out.push(event);
            if done(&out) {
                break;
            }
        }
        drop(send_jobs);
        drop(results);
        let _ = worker.join();
        out
    }

    const TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;

    fn rels(target: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="{target}"/></Relationships>"#
        )
    }

    /// A one-page Letter document.
    pub(crate) fn docx() -> Vec<u8> {
        let document = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Quarterly report</w:t></w:r></w:p><w:p><w:r><w:t>Revenue grew in every region.</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#;
        let rels = rels("word/document.xml");
        crate::ui::right_panel::preview::archive::tests::zip(&[
            ("[Content_Types].xml", TYPES.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("word/document.xml", document.as_bytes()),
        ])
    }

    /// One sheet of two rows.
    pub(crate) fn xlsx() -> Vec<u8> {
        let workbook = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Revenue" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
        let workbook_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let sheet = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Region</t></is></c><c r="B1" t="inlineStr"><is><t>Total</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>North</t></is></c><c r="B2"><v>42</v></c></row></sheetData></worksheet>"#;
        let rels = rels("xl/workbook.xml");
        crate::ui::right_panel::preview::archive::tests::zip(&[
            ("[Content_Types].xml", TYPES.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("xl/workbook.xml", workbook.as_bytes()),
            ("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ])
    }

    #[test]
    fn word_pages_lay_out_and_paint() {
        let out = events(Format::Word, docx(), vec![Job::Page { index: 0, scale: 0.5 }]);
        let pages = out.iter().find_map(|event| match event {
            Event::Pages { sizes, .. } => Some(sizes.clone()),
            _ => None,
        });
        let sizes = pages.expect("pages");
        assert!((sizes[0].0 - 816.).abs() < 2. && (sizes[0].1 - 1056.).abs() < 2., "{sizes:?}");
        let image = out.iter().find_map(|event| match event {
            Event::Rendered { image, .. } => Some(image.clone()),
            _ => None,
        });
        let size = image.expect("painted").size(0);
        assert_eq!((size.width.0, size.height.0), (408, 528));
    }

    #[test]
    fn sheets_list_and_paint_their_view() {
        let out = events(
            Format::Sheets,
            xlsx(),
            vec![Job::View { sheet: 0, origin: (0., 0.), size: (300., 120.), scale: 1. }],
        );
        let Some(Event::Sheets { names, active, .. }) = out.first() else {
            panic!("no sheets");
        };
        assert_eq!(names, &["Revenue".to_owned()]);
        assert_eq!(*active, 0);
        let image = out.iter().find_map(|event| match event {
            Event::View { image, .. } => Some(image.clone()),
            _ => None,
        });
        let size = image.expect("painted").size(0);
        assert_eq!((size.width.0, size.height.0), (300, 120));
    }

    #[test]
    fn sheets_copy_cells_as_they_show() {
        use crate::ui::right_panel::preview::sheet::{Addr, Range};
        let (send_jobs, inbox) = async_channel::unbounded();
        let range = Range { top: 0, left: 0, bottom: 1, right: 1 };
        send_jobs.try_send(Job::Copy { sheet: 0, range }).unwrap();
        send_jobs.try_send(Job::Position { sheet: 0, cell: Addr { row: 1, col: 1 } }).unwrap();
        let (events, results) = async_channel::unbounded();
        let worker = std::thread::spawn(move || serve(Format::Sheets, xlsx(), inbox, events));
        let mut copied = None;
        let mut layout = None;
        let mut position = None;
        while let Ok(event) = results.recv_blocking() {
            match event {
                Event::Layout { layout: found, .. } => layout = Some(found),
                Event::Copied(text) => copied = Some(text),
                Event::Position { start, next, .. } => position = Some((start, next)),
                _ => {}
            }
            if copied.is_some() && position.is_some() {
                break;
            }
        }
        drop(send_jobs);
        drop(results);
        let _ = worker.join();
        assert_eq!(copied.flatten().as_deref(), Some("Region\tTotal\r\nNorth\t42"));
        assert_eq!(layout.unwrap().used, Some(range));
        let (start, next) = position.unwrap();
        assert!(start.0 > 0. && start.1 > 0. && next.0 > start.0 && next.1 > start.1, "{start:?} {next:?}");
    }

    /// One sheet with `sheet`'s XML, and `styles` when given.
    fn workbook(sheet: &str, styles: Option<&str>) -> Vec<u8> {
        let types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#;
        let book = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
        let book_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;
        let sheet = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{sheet}</worksheet>"#);
        let styles = styles.map(|styles| format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{styles}</styleSheet>"#));
        let rels = rels("xl/workbook.xml");
        let mut parts = vec![
            ("[Content_Types].xml", types.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("xl/workbook.xml", book.as_bytes()),
            ("xl/_rels/workbook.xml.rels", book_rels.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ];
        if let Some(styles) = &styles {
            parts.push(("xl/styles.xml", styles.as_bytes()));
        }
        crate::ui::right_panel::preview::archive::tests::zip(&parts)
    }

    /// The worker's answers to `jobs`, one event each, after its opening events.
    fn answers(bytes: Vec<u8>, jobs: Vec<Job>) -> Vec<Event> {
        let (send_jobs, inbox) = async_channel::unbounded();
        let count = jobs.len();
        for job in jobs {
            send_jobs.try_send(job).unwrap();
        }
        let (events, results) = async_channel::unbounded();
        let worker = std::thread::spawn(move || serve(Format::Sheets, bytes, inbox, events));
        let mut out = Vec::new();
        while let Ok(event) = results.recv_blocking() {
            let opening = matches!(event, Event::Sheets { .. }) || out.is_empty() && matches!(event, Event::Layout { .. });
            out.push(event);
            if !opening && out.len() >= count + 2 {
                break;
            }
        }
        drop(send_jobs);
        drop(results);
        let _ = worker.join();
        out.split_off(2)
    }

    #[test]
    fn columns_resize_in_pixels_of_the_default_font() {
        use crate::ui::right_panel::preview::sheet::Addr;
        use crate::ui::right_panel::preview::sheet_grid::Axis;
        for (family, digit) in [("Calibri", 15.), ("_x0056_erdana", 19.)] {
            let styles = format!(r#"<fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><sz val="22"/><name val="{family}"/></font></fonts><cellXfs count="1"><xf fontId="1" applyFont="1"/></cellXfs>"#);
            let bytes = workbook(r#"<sheetFormatPr defaultColWidth="30"/><sheetData><row r="1"><c r="A1"><v>42</v></c></row></sheetData>"#, Some(&styles));
            let at = || Job::Position { sheet: 0, cell: Addr { row: 0, col: 0 } };
            let resize = |delta: f32| Job::Resize { sheet: 0, axis: Axis::Column, index: 0, delta };
            let out = answers(bytes, vec![at(), resize(35.), at(), resize(10_000.), at(), resize(-10_000.), at(), resize(f32::NAN)]);
            let widths: Vec<f32> = out
                .iter()
                .filter_map(|event| match event {
                    Event::Position { start, next, .. } => Some(next.0 - start.0),
                    _ => None,
                })
                .collect();
            let initial = 30. * digit;
            assert_eq!(widths, [initial, initial + 35., 255. * digit, 16.], "{family}");
            let resized: Vec<bool> = out
                .iter()
                .filter_map(|event| match event {
                    Event::Resized { content, .. } => Some(content.is_some()),
                    _ => None,
                })
                .collect();
            assert_eq!(resized, [true, true, true, false]);
        }
    }

    #[test]
    fn frozen_panes_and_the_saved_scroll_reach_the_grid() {
        use crate::ui::right_panel::preview::sheet_grid::{Frozen, frozen_size};
        let sheet = r#"<sheetViews><sheetView workbookViewId="0"><pane xSplit="1" ySplit="1" topLeftCell="C5" state="frozen"/></sheetView></sheetViews><sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="40"><c r="J40"><v>2</v></c></row></sheetData>"#;
        let (send_jobs, inbox) = async_channel::unbounded();
        let (events, results) = async_channel::unbounded();
        let worker = std::thread::spawn(move || serve(Format::Sheets, workbook(sheet, None), inbox, events));
        let mut layout = None;
        let mut tracks = None;
        while let Ok(event) = results.recv_blocking() {
            match event {
                Event::Layout { layout: found, .. } => {
                    let at = found.initial;
                    layout = Some(found);
                    send_jobs.try_send(Job::View { sheet: 0, origin: at, size: (400., 200.), scale: 1. }).unwrap();
                }
                Event::View { tracks: found, .. } => {
                    tracks = Some(found);
                    break;
                }
                _ => {}
            }
        }
        drop(send_jobs);
        drop(results);
        let _ = worker.join();
        let layout = layout.unwrap();
        assert_eq!(layout.frozen, Frozen { rows: 1, cols: 1 });
        // Scrolled to C5 past the panes: one column and three rows on.
        assert!(layout.initial.0 > 0. && layout.initial.1 > 0., "{:?}", layout.initial);
        let tracks = tracks.unwrap();
        assert_eq!((tracks.columns[0].0, tracks.columns[1].0), (0, 2));
        assert_eq!((tracks.rows[0].0, tracks.rows[1].0), (0, 4));
        let panes = frozen_size(&tracks, layout.frozen);
        assert_eq!(panes, (tracks.columns[0].2, tracks.rows[0].2));
        assert!(panes.0 > 0. && panes.1 > 0.);
    }

    #[test]
    fn damaged_files_say_so() {
        let out = events(Format::Word, b"not a zip".to_vec(), Vec::new());
        assert!(
            matches!(&out[..], [Event::Failed(message)] if message == "This file is damaged or is not a valid Office document."),
        );
        assert_eq!(super::plural(1, "page", "pages"), "1 page");
        assert_eq!(super::plural(3, "slide", "slides"), "3 slides");
    }
}
