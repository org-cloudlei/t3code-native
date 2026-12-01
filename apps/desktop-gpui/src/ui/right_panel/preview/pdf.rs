//! `PdfViewer`: the document's pages stacked down a scrolling pane, fitted to its width or
//! zoomed in 25% steps, with page navigation and the file's Save. Pages are drawn by hayro, a
//! pure-Rust PDF rasterizer, on a thread of the document's own, each once at the width it shows,
//! and only those near the visible part of the pane. Find reads each page's text on the same
//! thread, a page at a time between drawing jobs, and marks the runs that match.

use super::pdf_text::{self, MAX_FIND_TEXT};
use super::{Target, action, failure, fetch, loading, toolbar};
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// `pdfLayout.ts`.
const GAP: f32 = 16.;
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 3.;
const ZOOM_STEP: f32 = 0.25;
/// Pages kept decoded around the visible ones.
const KEPT_PAGES: usize = 12;
/// The pause after typing before a search starts.
const FIND_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

/// `pdfPageWidth`: the fitted width, or the first page's width at the zoom.
pub fn page_width(viewport: f32, first_page: f32, zoom: Option<f32>) -> (f32, f32) {
    let fit = (viewport - 2. * GAP).max(1.);
    match zoom {
        Some(zoom) => (zoom, first_page * zoom),
        None => (fit / first_page.max(1.), fit),
    }
}

/// `stepPdfZoom`.
pub fn step_zoom(scale: f32, direction: f32) -> f32 {
    if direction > 0. {
        MAX_ZOOM.min(scale + ZOOM_STEP)
    } else {
        MIN_ZOOM.max(scale - ZOOM_STEP)
    }
}

/// `pdfPageOffsets`: each page's top, then the end of the last.
pub fn page_offsets(ratios: &[f32], width: f32) -> Vec<f32> {
    let mut offsets = vec![GAP];
    for ratio in ratios {
        let last = *offsets.last().unwrap_or(&GAP);
        offsets.push(last + width * ratio + GAP);
    }
    offsets
}

/// `currentPdfPage`.
pub fn current_page(offsets: &[f32], count: usize, scroll_top: f32) -> usize {
    (0..count)
        .find(|index| offsets[index + 1] > scroll_top + GAP + 1.)
        .unwrap_or(0)
}

/// `visiblePdfPages`: one viewport above and two below stay drawn.
pub fn visible_pages(offsets: &[f32], count: usize, scroll_top: f32, height: f32) -> Vec<usize> {
    (0..count)
        .filter(|&index| {
            offsets[index + 1] >= scroll_top - height && offsets[index] <= scroll_top + height * 3.
        })
        .collect()
}

enum Job {
    Open(String),
    Render { page: usize, width: u32 },
    /// A page's selectable text.
    Text(usize),
    /// An empty query only stops the search under way.
    Find { query: String, generation: u64 },
}

/// The runs that match on each matching page, as fractions of the page.
type Hits = Vec<(usize, Vec<[f32; 4]>)>;

enum Event {
    Opened(Vec<(f32, f32)>),
    Password { incorrect: bool },
    Failed(String),
    Rendered {
        page: usize,
        width: u32,
        image: Arc<RenderImage>,
    },
    Found {
        generation: u64,
        hits: Hits,
        done: bool,
    },
    Text(usize, super::text_layer::PageText),
    FindFailed {
        generation: u64,
        message: String,
    },
}

/// `PdfViewer`'s find state.
#[derive(Default)]
struct Find {
    input: Option<(Entity<InputState>, Subscription)>,
    query: String,
    generation: u64,
    hits: Hits,
    current: usize,
    searching: bool,
    error: Option<String>,
    debounce: Option<Task<()>>,
}

enum Status {
    Loading,
    Password { incorrect: bool },
    Failed(String),
    Ready,
}

pub struct PdfPreview {
    target: Target,
    status: Status,
    jobs: Option<async_channel::Sender<Job>>,
    /// Each page's size in points.
    pages: Vec<(f32, f32)>,
    rendered: HashMap<usize, (u32, Arc<RenderImage>)>,
    in_flight: Option<(usize, u32)>,
    zoom: Option<f32>,
    /// A page to bring into view once the layout knows the pages.
    jump: Option<usize>,
    scroll: ScrollHandle,
    viewport: Rc<Cell<Size<Pixels>>>,
    seen_offset: Rc<Cell<Pixels>>,
    /// Made with the first prompt, which needs the window.
    password: Option<(Entity<InputState>, Subscription)>,
    find: Find,
    focus: FocusHandle,
    /// The text layers of the pages near the view, and the pages whose text was asked for.
    texts: HashMap<usize, (Rc<super::text_layer::PageText>, Option<Rc<super::text_layer::Layer>>)>,
    asked: std::collections::HashSet<usize>,
    _events: Option<Task<()>>,
}

impl PdfPreview {
    pub fn new(target: Target, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            target,
            status: Status::Loading,
            jobs: None,
            pages: Vec::new(),
            rendered: HashMap::new(),
            in_flight: None,
            zoom: None,
            jump: None,
            scroll: ScrollHandle::new(),
            viewport: Rc::default(),
            seen_offset: Rc::default(),
            password: None,
            find: Find::default(),
            focus: cx.focus_handle(),
            texts: HashMap::new(),
            asked: Default::default(),
            _events: None,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.status = Status::Loading;
        self.pages.clear();
        self.rendered.clear();
        self.in_flight = None;
        self.texts.clear();
        self.asked.clear();
        // `WorkspaceBrowserPreview`: a PDF reads through the host `media-file` route.
        let reply = fetch::bytes(self.target.resource(false, false), fetch::MAX_DOCUMENT, cx);
        self.open(reply, cx);
    }

    fn open(&mut self, reply: fetch::Reply, cx: &mut Context<Self>) {
        let (jobs, inbox) = async_channel::unbounded::<Job>();
        let (events, results) = async_channel::unbounded::<Event>();
        self.jobs = Some(jobs);
        self._events = Some(cx.spawn(async move |this, cx| {
            let bytes = match reply.recv().await {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.status = Status::Failed(error);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let _ = std::thread::Builder::new()
                .name("pdf".into())
                .spawn(move || serve(bytes, inbox, events));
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
        cx.notify();
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Opened(pages) => {
                self.pages = pages;
                self.status = Status::Ready;
            }
            Event::Password { incorrect } => self.status = Status::Password { incorrect },
            Event::Failed(error) => self.status = Status::Failed(error),
            Event::Rendered { page, width, image } => {
                if self.in_flight == Some((page, width)) {
                    self.in_flight = None;
                }
                self.rendered.insert(page, (width, image));
            }
            Event::Found {
                generation,
                hits,
                done,
            } if generation == self.find.generation => {
                let first = self.find.hits.is_empty().then(|| hits.first().map(|(page, _)| *page));
                self.find.hits = hits;
                self.find.searching = !done;
                if let Some(Some(page)) = first {
                    self.jump = Some(page);
                }
            }
            Event::Text(page, text) => {
                self.texts.insert(page, (Rc::new(text), None));
            }
            Event::FindFailed { generation, message } if generation == self.find.generation => {
                self.find.searching = false;
                self.find.error = Some(message);
            }
            Event::Found { .. } | Event::FindFailed { .. } => {}
        }
    }

    fn find_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.find.input {
            crate::ui::widgets::sync_placeholder(input, crate::i18n::t("Find in PDF"), window, cx);
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::t("Find in PDF")));
        let subscription = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let query = input.read(cx).value().to_string();
                this.set_query(query, cx);
            }
        });
        self.find.input = Some((input.clone(), subscription));
        input
    }

    /// A new query: the matches clear, and the search starts once typing pauses.
    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        if query == self.find.query {
            return;
        }
        self.find.query = query.clone();
        self.find.generation += 1;
        self.find.hits.clear();
        self.find.current = 0;
        self.find.error = None;
        let generation = self.find.generation;
        if query.trim().is_empty() {
            self.find.searching = false;
            self.find.debounce = None;
            if let Some(jobs) = &self.jobs {
                let _ = jobs.try_send(Job::Find {
                    query: String::new(),
                    generation,
                });
            }
            cx.notify();
            return;
        }
        self.find.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIND_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                this.find.searching = true;
                if let Some(jobs) = &this.jobs {
                    let _ = jobs.try_send(Job::Find { query, generation });
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn password_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.password {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        let subscription =
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.unlock(window, cx);
                }
            });
        self.password = Some((input.clone(), subscription));
        input
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.password else { return };
        let input = input.clone();
        let password = input.read(cx).value().to_string();
        if password.is_empty() {
            return;
        }
        input.update(cx, |state, cx| state.set_value("", window, cx));
        if let Some(jobs) = &self.jobs {
            let _ = jobs.try_send(Job::Open(password));
        }
        self.status = Status::Loading;
        cx.notify();
    }

    fn layout(&self) -> (f32, f32, Vec<f32>) {
        let viewport = f32::from(self.viewport.get().width);
        let first = self.pages.first().map_or(612., |(w, _)| *w);
        let (scale, width) = page_width(viewport, first, self.zoom);
        let ratios: Vec<f32> = self.pages.iter().map(|(w, h)| h / w.max(1.)).collect();
        (scale, width, page_offsets(&ratios, width))
    }

    fn scroll_top(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    fn show_page(&mut self, index: usize, cx: &mut Context<Self>) {
        let (_, _, offsets) = self.layout();
        let top = (offsets.get(index).copied().unwrap_or(GAP) - GAP).max(0.);
        let offset = self.scroll.offset();
        self.scroll.set_offset(point(offset.x, px(-top)));
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: Option<f32>, cx: &mut Context<Self>) {
        // The page in view stays in view at the new width.
        let (_, width, offsets) = self.layout();
        let top = self.scroll_top();
        let current = current_page(&offsets, self.pages.len(), top);
        let within = top - (offsets.get(current).copied().unwrap_or(GAP) - GAP);
        self.zoom = zoom;
        let (_, next_width, next_offsets) = self.layout();
        let next_top = next_offsets.get(current).copied().unwrap_or(GAP) - GAP
            + within * next_width / width.max(1.);
        let x = if zoom.is_none() {
            px(0.)
        } else {
            self.scroll.offset().x
        };
        self.scroll.set_offset(point(x, px(-next_top.max(0.))));
        cx.notify();
    }

    /// Asks for the next visible page not drawn at this width, one at a time.
    fn request(&mut self, visible: &[usize], width: f32, window: &Window) {
        if self.in_flight.is_some() {
            return;
        }
        let pixels = (width * window.scale_factor()).round().max(1.) as u32;
        let Some(page) = visible
            .iter()
            .copied()
            .find(|page| self.rendered.get(page).is_none_or(|(w, _)| *w != pixels))
        else {
            return;
        };
        if let Some(jobs) = &self.jobs
            && jobs
                .try_send(Job::Render {
                    page,
                    width: pixels,
                })
                .is_ok()
        {
            self.in_flight = Some((page, pixels));
        }
        // Pages far from view give their memory back.
        if self.rendered.len() > KEPT_PAGES {
            let near: std::collections::HashSet<usize> = visible.iter().copied().collect();
            self.rendered.retain(|page, _| near.contains(page));
        }
    }

    fn render_toolbar(
        &mut self,
        current: usize,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let input = self.find_input(window, cx);
        let ready = matches!(self.status, Status::Ready);
        let count = self.pages.len();
        let label = if ready {
            crate::i18n::t_with(
                "{count, plural, one {{current} / {count} page} other {{current} / {count} pages}}",
                &[("count", &crate::i18n::number(count)), ("current", &(current + 1).to_string())],
            )
        } else {
            "PDF".into()
        };
        let target = self.target.clone();
        toolbar(cx)
            .text_color(cx.theme().foreground)
            .child(div().mr_auto().px_1().child(label))
            .child({
                let enabled = ready && current > 0;
                action("pdf-previous", Lucide::ChevronUp, "Previous page", None, enabled, cx)
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.show_page(current - 1, cx)
                        }))
                    })
            })
            .child({
                let enabled = ready && current + 1 < count;
                action("pdf-next", Lucide::ChevronDown, "Next page", None, enabled, cx).when(
                    enabled,
                    |d| d.on_click(cx.listener(move |this, _, _, cx| this.show_page(current + 1, cx))),
                )
            })
            .child({
                let enabled = scale > MIN_ZOOM;
                action("pdf-zoom-out", Lucide::Minus, "Zoom out", None, enabled, cx).when(
                    enabled,
                    |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.set_zoom(Some(step_zoom(scale, -1.)), cx)
                        }))
                    },
                )
            })
            .child(
                div()
                    .min_w(px(56.))
                    .text_center()
                    .child(match self.zoom {
                        None => crate::i18n::t("Fit width"),
                        Some(_) => format!("{}%", (scale * 100.).round()),
                    }),
            )
            .child({
                let enabled = scale < MAX_ZOOM;
                action("pdf-zoom-in", Lucide::Plus, "Zoom in", None, enabled, cx).when(
                    enabled,
                    |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.set_zoom(Some(step_zoom(scale, 1.)), cx)
                        }))
                    },
                )
            })
            .child(
                action("pdf-fit", Lucide::Scan, "Fit width", None, true, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.set_zoom(None, cx))),
            )
            .child(self.render_find(&input, cx))
            .when(!self.find.query.is_empty(), |d| {
                let count = self.find.hits.len();
                let status = if self.find.searching {
                    crate::i18n::t("Searching…")
                } else if let Some(error) = &self.find.error {
                    crate::i18n::t(error)
                } else {
                    format!("{}/{count}", if count > 0 { self.find.current + 1 } else { 0 })
                };
                d.child(div().child(status)).child(
                    action("pdf-find-next", Lucide::ChevronDown, "Next matching page", None, count > 0, cx)
                        .when(count > 0, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                let next = (this.find.current + 1) % count;
                                this.find.current = next;
                                if let Some((page, _)) = this.find.hits.get(next) {
                                    let page = *page;
                                    this.show_page(page, cx);
                                }
                            }))
                        }),
                )
            })
            .child(
                action("pdf-save", Lucide::Download, "Save file", None, true, cx)
                    .on_click(move |_, _, cx| super::download(&target, cx)),
            )
    }
}

impl PdfPreview {
    /// The compact `Find in PDF` field; Escape clears a query before anything else sees it.
    fn render_find(&self, input: &Entity<InputState>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let focus = input.read(cx).focus_handle(cx);
        let field = crate::ui::widgets::input_focus_ring(
            div()
                .w(px(112.))
                .h(px(28.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.input)
                .bg(crate::ui::dialog::control_fill(cx))
                .flex()
                .items_center()
                .debug_selector(|| "Find in PDF".into())
                .child(
                    gpui_kit::component::input::Input::new(input)
                        .appearance(false)
                        .px(px(8.))
                        .h(px(26.))
                        .tw_xs(),
                ),
            &focus,
            cx,
        );
        let cleared = input.clone();
        div()
            .capture_action(cx.listener(move |this, _: &gpui_kit::component::input::Escape, window, cx| {
                if this.find.query.is_empty() {
                    return;
                }
                cx.stop_propagation();
                cleared.update(cx, |state, cx| state.set_value("", window, cx));
                this.set_query(String::new(), cx);
            }))
            .child(field)
            .into_any_element()
    }
}

/// Opens the document, asking for a password while it needs one, then draws pages on request.
fn serve(bytes: Vec<u8>, jobs: async_channel::Receiver<Job>, events: async_channel::Sender<Event>) {
    use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
    let data = Arc::new(bytes);
    let mut password = String::new();
    let mut asked = false;
    let pdf = loop {
        match Pdf::new_with_password(data.clone(), &password) {
            Ok(pdf) => break pdf,
            Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected)) => {
                let _ = events.send_blocking(Event::Password { incorrect: asked });
                asked = true;
                loop {
                    match jobs.recv_blocking() {
                        Ok(Job::Open(next)) => {
                            password = next;
                            break;
                        }
                        Ok(_) => continue,
                        Err(_) => return,
                    }
                }
            }
            Err(LoadPdfError::Decryption(_)) => {
                let _ = events.send_blocking(Event::Failed(
                    "This PDF uses encryption this viewer cannot open. Save it to open in another app."
                        .into(),
                ));
                return;
            }
            Err(LoadPdfError::Invalid) => {
                let _ = events.send_blocking(Event::Failed("Unable to open PDF.".into()));
                return;
            }
        }
    };
    let pages = pdf.pages();
    let sizes: Vec<(f32, f32)> = pages.iter().map(|page| page.render_dimensions()).collect();
    if sizes.is_empty() {
        let _ = events.send_blocking(Event::Failed("Unable to open PDF.".into()));
        return;
    }
    let _ = events.send_blocking(Event::Opened(sizes.clone()));
    let cache = hayro::RenderCache::new();
    let interpreter = hayro::hayro_interpret::InterpreterSettings::default();
    let settings = hayro::RenderSettings::default();
    let mut texts: Vec<Option<Vec<pdf_text::Run>>> = vec![None; pages.len()];
    // The search under way: its query, generation, next page, hits and text read so far.
    let mut search: Option<(String, u64, usize, Hits, usize)> = None;
    loop {
        let job = if search.is_some() {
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
        let (page, width) = match job {
            Some(Job::Render { page, width }) => (page, width),
            Some(Job::Find { query, generation }) => {
                search = (!query.trim().is_empty()).then(|| (query, generation, 0, Vec::new(), 0));
                continue;
            }
            Some(Job::Open(_)) => continue,
            Some(Job::Text(page)) => {
                let (Some(source), Some(slot)) = (pages.get(page), texts.get_mut(page)) else { continue };
                let runs = slot.get_or_insert_with(|| pdf_text::page_runs(source));
                if events.send_blocking(Event::Text(page, pdf_text::selectable(runs))).is_err() {
                    return;
                }
                continue;
            }
            None => {
                let Some((query, generation, next, hits, size)) = search.as_mut() else {
                    continue;
                };
                let generation = *generation;
                let (Some(source), Some(slot)) = (pages.get(*next), texts.get_mut(*next)) else {
                    let _ = events.send_blocking(Event::Found {
                        generation,
                        hits: std::mem::take(hits),
                        done: true,
                    });
                    search = None;
                    continue;
                };
                let runs = slot.get_or_insert_with(|| pdf_text::page_runs(source));
                let text: String = runs.iter().map(|run| run.text.as_str()).collect();
                *size += text.len();
                if *size > MAX_FIND_TEXT {
                    let _ = events.send_blocking(Event::FindFailed {
                        generation,
                        message: "This PDF has too much text to search. Save it to search in another app."
                            .into(),
                    });
                    search = None;
                    continue;
                }
                if pdf_text::includes(&text, query) {
                    let strings: Vec<&str> = runs.iter().map(|run| run.text.as_str()).collect();
                    let marked = pdf_text::match_runs(&strings, query);
                    let boxes = runs
                        .iter()
                        .zip(marked)
                        .filter_map(|(run, hit)| hit.then_some(run.bounds))
                        .collect();
                    hits.push((*next, boxes));
                    if hits.len() == 1 {
                        let _ = events.send_blocking(Event::Found {
                            generation,
                            hits: hits.clone(),
                            done: false,
                        });
                    }
                }
                *next += 1;
                continue;
            }
        };
        let (Some(source), Some((points, _))) = (pages.get(page), sizes.get(page)) else {
            continue;
        };
        let scale = width as f32 / points.max(1.);
        let pixmap = hayro::render(
            source,
            &cache,
            &interpreter,
            &settings,
            &hayro::PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        let (w, h) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
        let mut pixels = pixmap.data_as_u8_slice().to_vec();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let Some(buffer) = image::RgbaImage::from_raw(w, h, pixels) else {
            continue;
        };
        let image = Arc::new(RenderImage::new([image::Frame::new(buffer)]));
        if events
            .send_blocking(Event::Rendered { page, width, image })
            .is_err()
        {
            return;
        }
    }
}

impl Render for PdfPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (scale, width, offsets) = self.layout();
        let count = self.pages.len();
        let viewport = self.viewport.get();
        let top = self.scroll_top();
        let current = if count > 0 {
            current_page(&offsets, count, top)
        } else {
            0
        };
        if f32::from(viewport.width) > 0.
            && let Some(page) = self.jump.take()
        {
            self.show_page(page, cx);
        }
        let bar = self.render_toolbar(current, scale, window, cx);
        let password = matches!(self.status, Status::Password { .. })
            .then(|| self.password_input(window, cx));
        let watch = {
            let viewport = self.viewport.clone();
            let seen = self.seen_offset.clone();
            let handle = self.scroll.clone();
            let view = cx.entity().downgrade();
            canvas(
                move |bounds, _, cx| {
                    let offset = handle.offset().y;
                    let resized = viewport.replace(bounds.size) != bounds.size;
                    if resized || seen.replace(offset) != offset {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        let body: AnyElement = match &self.status {
            Status::Loading => loading(cx),
            Status::Failed(error) => {
                let view = cx.entity().downgrade();
                failure(
                    error.clone(),
                    Some(Rc::new(move |cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.load(cx));
                    })),
                    cx,
                )
            }
            Status::Password { incorrect } => super::password_prompt(
                password.as_ref().expect("made above"),
                *incorrect,
                cx.listener(|this, _: &ClickEvent, window, cx| this.unlock(window, cx)),
                cx,
            ),
            Status::Ready => {
                let visible = visible_pages(&offsets, count, top, f32::from(viewport.height));
                self.request(&visible, width, window);
                self.texts.retain(|page, _| visible.contains(page));
                self.asked.retain(|page| visible.contains(page));
                for &page in &visible {
                    match self.texts.get_mut(&page) {
                        Some((_, layer @ None)) => *layer = Some(super::text_layer::Layer::new(window, cx)),
                        Some(_) => {}
                        None => {
                            if self.asked.insert(page)
                                && let Some(jobs) = &self.jobs
                            {
                                let _ = jobs.try_send(Job::Text(page));
                            }
                        }
                    }
                }
                let left = GAP.max((f32::from(viewport.width) - width) / 2.);
                let pages: Vec<AnyElement> = visible
                    .iter()
                    .map(|&index| {
                        let (w, h) = self.pages[index];
                        let height = width * h / w.max(1.);
                        let marks: Vec<AnyElement> = self
                            .find
                            .hits
                            .iter()
                            .find(|(page, _)| *page == index)
                            .map(|(_, boxes)| {
                                boxes
                                    .iter()
                                    .map(|[x0, y0, x1, y1]| {
                                        div()
                                            .absolute()
                                            .left(px(x0 * width))
                                            .top(px(y0 * height))
                                            .w(px((x1 - x0) * width))
                                            .h(px((y1 - y0) * height))
                                            .bg(rgba(0xffc80066))
                                            .into_any_element()
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        div()
                            .absolute()
                            .top(px(offsets[index]))
                            .left(px(left))
                            .w(px(width))
                            .h(px(height))
                            .bg(white())
                            .shadow_sm()
                            .when_some(self.rendered.get(&index), |d, (_, image)| {
                                d.child(
                                    img(image.clone())
                                        .size_full()
                                        .object_fit(ObjectFit::Fill),
                                )
                            })
                            .children(marks)
                            .when_some(self.texts.get(&index), |d, (text, layer)| {
                                d.when_some(layer.clone(), |d, layer| {
                                    d.child(super::text_layer::TextLayer {
                                        id: ("pdf-text", index).into(),
                                        layer,
                                        text: text.clone(),
                                        order: index as u64,
                                        color: rgba(0x4a90e266).into(),
                                        links: Vec::new(),
                                    })
                                })
                            })
                            .into_any_element()
                    })
                    .collect();
                let total = offsets.last().copied().unwrap_or(GAP);
                div()
                    .id("pdf-pages")
                    .debug_selector(|| "PDF pages".into())
                    .track_focus(&self.focus)
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                    .child(
                        div()
                            .relative()
                            .h(px(total))
                            .min_w(px(width + 2. * GAP))
                            .children(pages),
                    )
                    .into_any_element()
            }
        };
        let find = self.find.input.as_ref().map(|(input, _)| input.clone());
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .tw_xs()
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                if keys.modifiers.secondary(cx) && keys.key == "f"
                    && let Some(input) = &find
                {
                    cx.stop_propagation();
                    input.update(cx, |state, cx| state.focus(window, cx));
                }
                // `selectRenderedContentOnSelectAll`: the text of the pages drawn.
                if keys.modifiers.secondary(cx) && !keys.modifiers.alt && keys.key == "a" {
                    cx.stop_propagation();
                    for (text, layer) in this.texts.values() {
                        if let Some(layer) = layer {
                            layer.select_all(text, cx);
                        }
                    }
                    window.refresh();
                }
            }))
            .child(bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .bg(theme.muted.opacity(0.4))
                    .child(watch)
                    .child(body)
                    .child(crate::ui::widgets::scrollbar("pdf-scrollbar", &self.scroll, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{current_page, page_offsets, page_width, step_zoom, visible_pages};

    #[test]
    fn pages_follow_the_web_layout() {
        assert_eq!(page_width(632., 600., None), (1., 600.));
        assert_eq!(page_width(632., 600., Some(0.5)), (0.5, 300.));
        let offsets = page_offsets(&[1.5, 1.5, 1.5], 100.);
        assert_eq!(offsets, [16., 182., 348., 514.]);
        assert_eq!(current_page(&offsets, 3, 0.), 0);
        assert_eq!(current_page(&offsets, 3, 170.), 1);
        assert_eq!(visible_pages(&offsets, 3, 0., 100.), [0, 1]);
        assert_eq!(step_zoom(1., 1.), 1.25);
        assert_eq!(step_zoom(0.25, -1.), 0.25);
    }
}
