//! `PdfViewer`: the document's pages stacked down a scrolling pane, fitted to its width or
//! zoomed in 25% steps, with page navigation and the file's Save. Pages are drawn by hayro, a
//! pure-Rust PDF rasterizer, on a thread of the document's own, each once at the width it shows,
//! and only those near the visible part of the pane.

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
}

enum Event {
    Opened(Vec<(f32, f32)>),
    Password { incorrect: bool },
    Failed(String),
    Rendered {
        page: usize,
        width: u32,
        image: Arc<RenderImage>,
    },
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
    scroll: ScrollHandle,
    viewport: Rc<Cell<Size<Pixels>>>,
    seen_offset: Rc<Cell<Pixels>>,
    /// Made with the first prompt, which needs the window.
    password: Option<(Entity<InputState>, Subscription)>,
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
            scroll: ScrollHandle::new(),
            viewport: Rc::default(),
            seen_offset: Rc::default(),
            password: None,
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
        // `WorkspaceBrowserPreview`: a PDF reads through the host `media-file` route.
        let reply = fetch::bytes(self.target.resource(false, false), fetch::MAX_DOCUMENT, cx);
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
        }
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

    fn render_toolbar(&self, current: usize, scale: f32, cx: &mut Context<Self>) -> Div {
        let ready = matches!(self.status, Status::Ready);
        let count = self.pages.len();
        let label = if ready {
            format!(
                "{} / {count} {}",
                current + 1,
                if count == 1 { "page" } else { "pages" }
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
                        None => "Fit width".to_owned(),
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
            .child(
                action("pdf-save", Lucide::Download, "Save file", None, true, cx)
                    .on_click(move |_, _, cx| super::download(&target, cx)),
            )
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
    while let Ok(job) = jobs.recv_blocking() {
        let Job::Render { page, width } = job else {
            continue;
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
        let bar = self.render_toolbar(current, scale, cx);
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
                let left = GAP.max((f32::from(viewport.width) - width) / 2.);
                let pages: Vec<AnyElement> = visible
                    .iter()
                    .map(|&index| {
                        let (w, h) = self.pages[index];
                        let height = width * h / w.max(1.);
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
                            .into_any_element()
                    })
                    .collect();
                let total = offsets.last().copied().unwrap_or(GAP);
                div()
                    .id("pdf-pages")
                    .debug_selector(|| "PDF pages".into())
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
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .tw_xs()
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
