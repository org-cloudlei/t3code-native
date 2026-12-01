//! Word, PowerPoint and Excel files (`OfficeViewer` → `WordDocument`, `Presentation`,
//! `Spreadsheet`): BetterOffice, the engine the web runs as WebAssembly, opens the file on a
//! thread of its own and paints pages, slides or the visible part of a sheet with its tiny-skia
//! backends. Pages fit the pane's width, never past 100%, and draw only near the visible part.

use super::{Target, action, fetch, loading, unsupported};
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
}

enum Event {
    /// Each page's size in CSS pixels; `more` while later pages are still being laid out.
    Pages { sizes: Vec<(f32, f32)>, more: bool },
    Rendered {
        index: usize,
        scale: f32,
        image: Arc<RenderImage>,
    },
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
    Failed(String),
}

/// The frame's columns and rows: each one's sheet index and its span in the frame.
#[derive(Clone, Debug, Default)]
pub struct Tracks {
    pub columns: Vec<(u32, f32, f32)>,
    pub rows: Vec<(u32, f32, f32)>,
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

/// `paintHeaders`' sizes: the row numbers' width and the column letters' height.
const HEADER_WIDTH: f32 = 44.;
const HEADER_HEIGHT: f32 = 20.;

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

/// The document's engine, which answers jobs until the view lets go of it.
fn serve(format: Format, bytes: Vec<u8>, jobs: async_channel::Receiver<Job>, events: async_channel::Sender<Event>) {
    let send = |event: Event| events.send_blocking(event).is_ok();
    match format {
        Format::Word => {
            let options = betteroffice_docx::OpenOptions::default();
            let document = match betteroffice_docx::Document::open_with_options(&bytes, &options) {
                Ok(document) => document,
                Err(error) => {
                    send(Event::Failed(open_failure(error)));
                    return;
                }
            };
            let render = |index: usize, scale: f32| {
                document
                    .render_png(
                        betteroffice_docx::PngTarget { page: index },
                        &betteroffice_docx::RenderOptions { scale },
                    )
                    .ok()
            };
            // Pages are found by laying them out, one at a time between paint jobs.
            let mut sizes = Vec::new();
            let mut more = true;
            loop {
                let job = if more {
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
                match job {
                    Some(Job::Page { index, scale }) => {
                        if let Some(image) = render(index, scale).and_then(|page| decode(&page.bytes))
                            && !send(Event::Rendered { index, scale, image })
                        {
                            return;
                        }
                    }
                    Some(Job::View { .. }) => {}
                    None => {
                        let index = sizes.len();
                        match render(index, 0.25).and_then(|page| {
                            let image = decode(&page.bytes)?;
                            let size = image.size(0);
                            Some((size.width.0 as f32 / 0.25, size.height.0 as f32 / 0.25))
                        }) {
                            Some(size) => sizes.push(size),
                            None => more = false,
                        }
                        if index == 0 && sizes.is_empty() {
                            send(Event::Failed("The document produced no pages".into()));
                            return;
                        }
                        if sizes.len() > MAX_PAGES {
                            send(Event::Failed("Preview limited to 1,000 pages.".into()));
                            return;
                        }
                        if !send(Event::Pages {
                            sizes: sizes.clone(),
                            more,
                        }) {
                            return;
                        }
                    }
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
            if !send(Event::Pages {
                sizes: vec![size; count],
                more: false,
            }) {
                return;
            }
            while let Ok(job) = jobs.recv_blocking() {
                if let Job::Page { index, scale } = job
                    && let Some(image) = render(index, scale).and_then(|slide| decode(&slide.bytes))
                    && !send(Event::Rendered { index, scale, image })
                {
                    return;
                }
            }
        }
        Format::Sheets => {
            let options = betteroffice_xlsx::OpenOptions::default();
            let workbook = match betteroffice_xlsx::Workbook::open_with_options(&bytes, &options) {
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
            if !send(Event::Sheets {
                names: info.sheet_names.clone(),
                active,
                content,
            }) {
                return;
            }
            while let Ok(mut job) = jobs.recv_blocking() {
                // Only the newest view matters while scrolling.
                while let Ok(next) = jobs.try_recv() {
                    job = next;
                }
                let Job::View {
                    sheet,
                    origin,
                    size,
                    scale,
                } = job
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
                    })
                    .unwrap_or_default();
                if let Some(image) = workbook
                    .render_png(target, &options)
                    .ok()
                    .and_then(|png| decode(&png.bytes))
                    && !send(Event::View {
                        sheet,
                        origin,
                        image,
                        tracks: grid,
                    })
                {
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
    in_flight: Option<(usize, f32)>,
    sheets: Vec<String>,
    sheet: usize,
    content: Vec<(f32, f32)>,
    /// The sheet frame last painted: its sheet, origin, picture and tracks.
    view: Option<Frame>,
    /// The frame asked for: its sheet, origin and size.
    view_in_flight: Option<(usize, Point2, Point2)>,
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
            in_flight: None,
            sheets: Vec::new(),
            sheet: 0,
            content: Vec::new(),
            view: None,
            view_in_flight: None,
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
                        this.receive(event);
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        }));
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Pages { sizes, more } => {
                self.sizes = sizes;
                self.more = more;
                self.status = Status::Ready;
            }
            Event::Rendered { index, scale, image } => {
                if self.in_flight == Some((index, scale)) {
                    self.in_flight = None;
                }
                self.rendered.insert(index, (scale, image));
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

    fn current(&self, offsets: &[f32]) -> usize {
        let top = -f32::from(self.scroll.offset().y);
        (0..self.sizes.len())
            .find(|index| offsets[index + 1] > top + 24.)
            .unwrap_or(0)
    }

    fn show(&mut self, index: usize, cx: &mut Context<Self>) {
        let offsets = self.offsets();
        let top = offsets.get(index).copied().unwrap_or(PAD_Y) - 24.;
        let offset = self.scroll.offset();
        self.scroll.set_offset(point(offset.x, px(-top.max(0.))));
        cx.notify();
    }

    fn request(&mut self, visible: &[usize], window: &Window) {
        if self.in_flight.is_some() {
            return;
        }
        let device = window.scale_factor();
        let wanted = visible.iter().copied().find_map(|index| {
            let scale = (self.scale_for(self.sizes[index]) * device * 4.).ceil() / 4.;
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

    fn render_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
        let pages: Vec<AnyElement> = visible
            .iter()
            .map(|&index| {
                let size = self.sizes[index];
                let scale = self.scale_for(size);
                let (w, h) = (size.0 * scale, size.1 * scale);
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
                    .into_any_element()
            })
            .collect();
        let total = offsets.last().copied().unwrap_or(PAD_Y) - GAP + PAD_Y;
        let current = self.current(&offsets);
        let watch = self.watch(cx);
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .when(self.format == Format::Slides, |d| {
                d.child(
                    h_flex()
                        .h(px(28.))
                        .mb_3()
                        .flex_none()
                        .px_3()
                        .gap_2()
                        .child(
                            action("slide-previous", Lucide::ChevronLeft, "Previous slide", None, current > 0, cx)
                                .when(current > 0, |d| {
                                    d.on_click(cx.listener(move |this, _, _, cx| this.show(current - 1, cx)))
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
                                    d.on_click(cx.listener(move |this, _, _, cx| this.show(current + 1, cx)))
                                }),
                        ),
                )
            })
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
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .child(div().relative().w_full().h(px(total)).children(pages)),
                    )
                    .child(crate::ui::widgets::scrollbar("office-scrollbar", &self.scroll, cx)),
            )
            .into_any_element()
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
        if size.0 > 0. && !current && self.view_in_flight.is_none()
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
            self.view_in_flight = Some((self.sheet, scroll, size));
        }
        let watch = self.watch(cx);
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.sheet != index {
                            this.sheet = index;
                            this.view = None;
                            this.scroll.set_offset(point(px(0.), px(0.)));
                            cx.notify();
                        }
                    }))
            }));
        // `sheet-paint`'s colours: Excel's light headers on the sheet's white paper.
        let header: Hsla = rgb(0xf5f5f5).into();
        let label: Hsla = rgb(0x5c5c5c).into();
        let line: Hsla = rgb(0xd4d4d4).into();
        let edge: Hsla = rgb(0xbdbdbd).into();
        let scale = window.scale_factor().max(0.1);
        let frame = shown.map(|((x, y), image, tracks)| {
            // The frame was painted at `(x, y)`; it moves with the scroll until the next arrives.
            let shift = (x - scroll.0, y - scroll.1);
            let image_size = image.size(0);
            let cells = img(image)
                .absolute()
                .left(px(HEADER_WIDTH + shift.0))
                .top(px(HEADER_HEIGHT + shift.1))
                .w(px(image_size.width.0 as f32 / scale))
                .h(px(image_size.height.0 as f32 / scale));
            let columns = tracks.columns.iter().map(|(index, start, end)| {
                div()
                    .absolute()
                    .left(px(HEADER_WIDTH + shift.0 + start))
                    .top_0()
                    .w(px(end - start))
                    .h(px(HEADER_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_r_1()
                    .border_color(line)
                    .text_size(px(11.))
                    .text_color(label)
                    .child(super::table::column_label(*index as usize))
            });
            let rows = tracks.rows.iter().map(|(index, start, end)| {
                div()
                    .absolute()
                    .left_0()
                    .top(px(HEADER_HEIGHT + shift.1 + start))
                    .w(px(HEADER_WIDTH))
                    .h(px(end - start))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_b_1()
                    .border_color(line)
                    .text_size(px(11.))
                    .text_color(label)
                    .child((index + 1).to_string())
            });
            (cells, columns.collect::<Vec<_>>(), rows.collect::<Vec<_>>())
        });
        let (cells, columns, rows) = match frame {
            Some((cells, columns, rows)) => (Some(cells), columns, rows),
            None => (None, Vec::new(), Vec::new()),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(white())
                    .child(watch)
                    .children(cells)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(HEADER_WIDTH))
                            .right_0()
                            .h(px(HEADER_HEIGHT))
                            .overflow_hidden()
                            .bg(header)
                            .border_b_1()
                            .border_color(edge)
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
                            .bg(header)
                            .border_r_1()
                            .border_color(edge)
                            .child(div().relative().size_full().mt(px(-HEADER_HEIGHT)).children(rows)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w(px(HEADER_WIDTH))
                            .h(px(HEADER_HEIGHT))
                            .bg(header)
                            .border_r_1()
                            .border_b_1()
                            .border_color(edge),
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
                            .child(
                                div()
                                    .w(px(content.0.max(size.0) + HEADER_WIDTH))
                                    .h(px(content.1.max(size.1) + HEADER_HEIGHT)),
                            ),
                    )
                    .child(crate::ui::widgets::scrollbar("sheet-scrollbar", &self.scroll, cx)),
            )
            .child(tabs)
            .into_any_element()
    }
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
    fn damaged_files_say_so() {
        let out = events(Format::Word, b"not a zip".to_vec(), Vec::new());
        assert!(
            matches!(&out[..], [Event::Failed(message)] if message == "This file is damaged or is not a valid Office document."),
        );
        assert_eq!(super::plural(1, "page", "pages"), "1 page");
        assert_eq!(super::plural(3, "slide", "slides"), "3 slides");
    }
}
