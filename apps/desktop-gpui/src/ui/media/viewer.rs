//! The image viewer: `chat/ExpandedImageDialog.tsx` on `DialogPopup variant="media"`, with
//! `chat/ZoomableImage.tsx`'s zoom and pan and SnapShot captures' accessibility data
//! (`chat/SnapShotAttachmentDetails.tsx`).

use crate::i18n::t;
use crate::i18n::t_jsx;
use super::store::{self, State, Tier};
use super::{Item, Kind, Preview};
use crate::ui::markdown::{self, syntax};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

/// `MAX_ZOOM`.
const MAX_ZOOM: f32 = 8.;
/// How far an arrow key pans a zoomed image.
const PAN_STEP: f32 = 40.;
/// A press that moved further is a drag, not a click.
const DRAG_SLOP: f32 = 4.;

/// Opens `preview` over the window; focus returns where it was once it closes.
pub fn open(preview: Preview, window: &mut Window, cx: &mut App) {
    if preview.items.is_empty() {
        return;
    }
    let view = cx.new(|cx| Viewer::new(preview, cx));
    let focus = view.read(cx).focus.clone();
    crate::ui::details::overlay::open(view.into(), &focus, window, cx);
}

struct Drag {
    from: Point<Pixels>,
    scroll: Point<Pixels>,
}

pub struct Viewer {
    preview: Preview,
    index: usize,
    zoom: f32,
    /// How far the zoomed image is scrolled inside its box.
    scroll: Point<Pixels>,
    /// The window size the zoom was chosen at; a resize refits the image.
    zoomed_at: Size<Pixels>,
    drag: Option<Drag>,
    /// A press went down on the image, so its release may toggle the zoom.
    pressed: Option<Point<Pixels>>,
    dragged: bool,
    /// Items whose accessibility data shows in place of the screenshot.
    details: HashSet<usize>,
    /// The last raster each diagram was drawn with, kept while a sharper one is drawn.
    diagram: Option<(usize, Arc<RenderImage>)>,
    /// Where the image box was last drawn, for zooming at the pointer.
    viewport: Bounds<Pixels>,
    focus: FocusHandle,
}

/// What the image box knows of the item's size.
struct Fitted {
    natural: Size<f32>,
    /// The box: the image's size at this zoom, within the viewer.
    width: f32,
    height: f32,
    box_width: f32,
    box_height: f32,
}

impl Viewer {
    fn new(preview: Preview, cx: &mut Context<Self>) -> Self {
        let index = preview.index.min(preview.items.len().saturating_sub(1));
        Self {
            preview,
            index,
            zoom: 1.,
            scroll: Point::default(),
            zoomed_at: Size::default(),
            drag: None,
            pressed: None,
            dragged: false,
            details: HashSet::new(),
            diagram: None,
            viewport: Bounds::default(),
            focus: cx.focus_handle(),
        }
    }

    fn item(&self) -> &Item {
        &self.preview.items[self.index]
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::ui::details::overlay::close(window, cx);
    }

    fn navigate(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.preview.items.len() as isize;
        if count <= 1 {
            return;
        }
        self.index = ((self.index as isize + step).rem_euclid(count)) as usize;
        self.zoom = 1.;
        self.scroll = Point::default();
        self.drag = None;
        cx.notify();
    }

    /// `--media-width` and the image's height cap, for a window this size.
    fn bounds(window: &Window) -> (f32, f32, f32) {
        let viewport = window.viewport_size();
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let media_width = vw * 0.92 - if vw >= 640. { 96. } else { 0. };
        let max_height = (vh * 0.86).min(vh - 160.).max(1.);
        (media_width.max(1.), max_height, vw)
    }

    fn fit(&self, natural: Size<f32>, vector: bool, window: &Window) -> Fitted {
        let (media_width, max_height, vw) = Self::bounds(window);
        let fit = (if vector { f32::INFINITY } else { 1. })
            .min((vw * 0.92 - if vw >= 640. { 96. } else { 0. }) / natural.width.max(1.))
            .min(max_height / natural.height.max(1.));
        let width = natural.width * fit * self.zoom;
        let height = natural.height * fit * self.zoom;
        Fitted {
            natural,
            width,
            height,
            box_width: width.min(media_width),
            box_height: height.min(max_height),
        }
    }

    fn clamp_scroll(&mut self, fitted: &Fitted) {
        let max_x = (fitted.width - fitted.box_width).max(0.);
        let max_y = (fitted.height - fitted.box_height).max(0.);
        self.scroll = point(
            px(f32::from(self.scroll.x).clamp(0., max_x)),
            px(f32::from(self.scroll.y).clamp(0., max_y)),
        );
    }

    /// `changeZoom`: keeps the image point under `at` (window coordinates, else the box's
    /// middle) where it is.
    fn zoom_to(&mut self, next: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let next = next.clamp(1., MAX_ZOOM);
        if (next - self.zoom).abs() < f32::EPSILON {
            return;
        }
        let local = match at {
            Some(at) => at - self.viewport.origin,
            None => point(self.viewport.size.width / 2., self.viewport.size.height / 2.),
        };
        let anchor = (self.scroll + local).map(|v| v / self.zoom);
        self.zoom = next;
        self.scroll = anchor.map(|v| v * next) - local;
        cx.notify();
    }

    /// The item's natural size, as far as it is known.
    fn natural(&self, window: &mut Window, cx: &mut App) -> Option<(Size<f32>, Option<Arc<RenderImage>>)> {
        match &self.item().kind {
            Kind::Image(source) => {
                let full = store::image(source, Tier::Full, window, cx);
                match full {
                    State::Ready { image, natural } => Some((
                        size(natural.0 as f32, natural.1 as f32),
                        Some(image),
                    )),
                    State::Loading(known) => match store::image(source, Tier::Inline, window, cx) {
                        State::Ready { image, natural } => Some((
                            size(natural.0 as f32, natural.1 as f32),
                            Some(image),
                        )),
                        _ => known.map(|(w, h)| (size(w as f32, h as f32), None)),
                    },
                    State::Failed(_) => None,
                }
            }
            Kind::Diagram(layout, _) => Some((size(layout.width, layout.height), None)),
            Kind::Video(_) => None,
        }
    }

    fn failed(&self, window: &mut Window, cx: &mut App) -> bool {
        match &self.item().kind {
            Kind::Image(source) => matches!(
                store::image(source, Tier::Full, window, cx),
                State::Failed(_)
            ),
            _ => false,
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if key == "escape" {
            cx.stop_propagation();
            self.close(window, cx);
            return;
        }
        if modifiers.control || modifiers.platform || modifiers.alt {
            return;
        }
        // `ZoomableImage`'s keys: Enter toggles zoom, +/- step it, 0 fits; arrows pan.
        let showing_image = !self.details.contains(&self.index)
            && matches!(self.item().kind, Kind::Image(_) | Kind::Diagram(..));
        if showing_image {
            match key {
                "enter" | "space" => {
                    let next = if self.zoom > 1. { 1. } else { 2. };
                    self.zoom_to(next, None, cx);
                    cx.stop_propagation();
                    return;
                }
                "+" | "=" => {
                    self.zoom_to(self.zoom * 1.5, None, cx);
                    cx.stop_propagation();
                    return;
                }
                "-" => {
                    self.zoom_to(self.zoom / 1.5, None, cx);
                    cx.stop_propagation();
                    return;
                }
                "0" => {
                    self.zoom_to(1., None, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
            if self.zoom > 1. {
                let natural = self.natural(window, cx);
                let scrolls_x = natural.as_ref().is_some_and(|(natural, _)| {
                    let fitted = self.fit(*natural, self.item().vector, window);
                    fitted.width > fitted.box_width
                });
                let step = px(PAN_STEP);
                let pan = match key {
                    "left" if scrolls_x => Some(point(-step, px(0.))),
                    "right" if scrolls_x => Some(point(step, px(0.))),
                    "up" => Some(point(px(0.), -step)),
                    "down" => Some(point(px(0.), step)),
                    _ => None,
                };
                if let Some(pan) = pan {
                    self.scroll += pan;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
            }
        }
        match key {
            "left" => {
                self.navigate(-1, cx);
                cx.stop_propagation();
            }
            "right" => {
                self.navigate(1, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn render_image(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let item = self.item().clone();
        let Some((natural, image)) = self.natural(window, cx) else {
            return div().into_any_element();
        };
        let viewer = window.viewport_size();
        if self.zoomed_at != viewer {
            self.zoomed_at = viewer;
            self.zoom = 1.;
            self.scroll = Point::default();
        }
        let fitted = self.fit(natural, item.vector, window);
        self.clamp_scroll(&fitted);
        let image = match &item.kind {
            Kind::Diagram(layout, key) => {
                let scale = window.scale_factor();
                let mut palette = markdown::DiagramPalette::new(cx);
                palette.backdrop = Some(palette.bg);
                let raster = markdown::diagram_raster(
                    layout,
                    *key,
                    palette,
                    (fitted.width * scale).round() as u32,
                    (fitted.height * scale).round() as u32,
                    window.current_view(),
                    window,
                    cx,
                );
                match raster {
                    Some(raster) => {
                        self.diagram = Some((self.index, raster.clone()));
                        Some(raster)
                    }
                    None => self
                        .diagram
                        .as_ref()
                        .filter(|(index, _)| *index == self.index)
                        .map(|(_, raster)| raster.clone()),
                }
            }
            _ => image,
        };
        let zoomed = self.zoom > 1.;
        let dragging = self.drag.is_some();
        let view = cx.entity();
        let _ = fitted.natural;
        let viewport = div()
            .id("viewer-image")
            .relative()
            .w(px(fitted.box_width))
            .h(px(fitted.box_height))
            .overflow_hidden()
            .rounded(px(8.))
            .bg(theme.background)
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.25),
                offset: point(px(0.), px(25.)),
                blur_radius: px(50.),
                spread_radius: px(-12.),
                inset: false,
            }])
            .cursor(if zoomed {
                if dragging {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                }
            } else {
                // GPUI has no zoom-in cursor.
                CursorStyle::PointingHand
            })
            .when_some(image, |d, image| {
                d.child(
                    img(image)
                        .absolute()
                        .left(-self.scroll.x)
                        .top(-self.scroll.y)
                        .w(px(fitted.width))
                        .h(px(fitted.height))
                        // GPUI clips to a rectangle: a fitted picture rounds itself.
                        .when(!zoomed, |d| d.rounded(px(7.))),
                )
            })
            .child(
                canvas(
                    move |bounds, _, cx| {
                        view.update(cx, |this, _| this.viewport = bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.pressed = Some(event.position);
                    this.dragged = false;
                    if this.zoom > 1. {
                        this.drag = Some(Drag {
                            from: event.position,
                            scroll: this.scroll,
                        });
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(drag) = &this.drag else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                    cx.notify();
                    return;
                }
                let moved = event.position - drag.from;
                if f32::from(moved.x).hypot(f32::from(moved.y)) > DRAG_SLOP {
                    this.dragged = true;
                }
                this.scroll = drag.scroll - moved;
                cx.notify();
            }))
            // In the capture phase: the window's text selection takes a bubbling release.
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if event.button != MouseButton::Left || this.pressed.take().is_none() {
                        return;
                    }
                    let dragged = std::mem::take(&mut this.dragged);
                    this.drag = None;
                    // A press that panned keeps its zoom; a click toggles it at the pointer.
                    if !dragged && event.click_count < 2 {
                        let next = if this.zoom > 1. { 1. } else { 2. };
                        this.zoom_to(next, Some(event.position), cx);
                    }
                    cx.notify();
                }))
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let delta = event.delta.pixel_delta(px(16.));
                if event.modifiers.control || event.modifiers.platform {
                    // A trackpad pinch arrives as a ctrl-wheel.
                    let y = f32::from(delta.y);
                    if y != 0. {
                        this.zoom_to(this.zoom * (y * 0.01).exp(), Some(event.position), cx);
                    }
                    return;
                }
                if this.zoom > 1. {
                    this.scroll -= delta;
                    cx.notify();
                }
            }));
        viewport.into_any_element()
    }

    fn render_details(&self, snapshot: &Value, window: &Window, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (media_width, max_height, _) = Self::bounds(window);
        let Some((content, json)) = accessibility_details(snapshot) else {
            return div().into_any_element();
        };
        let dark = theme.is_dark();
        let highlights = json.then(|| syntax::highlight(&"json".into(), &content, dark));
        let text: SharedString = content.into();
        let styled = match highlights {
            Some(highlights) => StyledText::new(text).with_highlights(highlights.iter().cloned()),
            None => StyledText::new(text),
        };
        div()
            .id("viewer-accessibility")
            .w(px(media_width.min(42. * 16.)))
            .h(px(max_height.min(40. * 16.)))
            .overflow_y_scroll()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.background)
            .p_4()
            .font_family(theme.mono_font_family.clone())
            .tw(12., 20.)
            .text_color(theme.foreground)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(styled)
            .into_any_element()
    }

    /// `ExpandedMediaFailure` and the video frame: a black card with the reason and a way out.
    fn render_state(&self, message: Option<&str>, item: &Item, window: &Window, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (media_width, _, _) = Self::bounds(window);
        let video = matches!(item.kind, Kind::Video(_));
        let link = open_media_link(item, cx);
        v_flex()
            .id("viewer-state")
            .h(px(192.))
            .w(px(media_width.min(32. * 16.)))
            .items_center()
            .justify_center()
            .gap_3()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(black())
            .p_6()
            .tw_sm()
            .text_color(white())
            .on_click(|_, _, cx| cx.stop_propagation())
            .when(video, |d| {
                d.child(
                    div()
                        .size(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(black().opacity(0.5))
                        .child(svg().path("app-icons/PlayFilled.svg").size(px(16.)).text_color(white())),
                )
            })
            .when_some(message, |d, message| d.child(t(message)))
            .children(link)
            .into_any_element()
    }

    fn caption(&mut self, cx: &mut Context<Self>) -> Div {
        let item = self.item().clone();
        let count = self.preview.items.len();
        let mut text = item.name.to_string();
        if count > 1 {
            text.push_str(&format!(" ({}/{count})", self.index + 1));
        }
        let showing = self.details.contains(&self.index);
        let details = item.snapshot.as_ref().and_then(accessibility_details);
        let toggle = details.as_ref().map(|(_, json)| {
            let label = if showing {
                "Show screenshot"
            } else if *json {
                "Show accessibility JSON"
            } else {
                "Show extracted text"
            };
            let index = self.index;
            overlay_button("viewer-contents", if showing { "icons/image.svg" } else { "icons/text.svg" }, cx)
                .tooltip(tip(t(label)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.details.remove(&index) {
                        this.details.insert(index);
                    }
                    cx.notify();
                }))
                .into_any_element()
        });
        let contents = if toggle.is_none() {
            item.snapshot.as_ref().map(|_| snapshot_contents(cx))
        } else {
            None
        };
        h_flex()
            .mt_2()
            .justify_center()
            .gap(px(6.))
            .tw_xs()
            .text_color(white().opacity(0.8))
            .child(div().truncate().child(text))
            .children(toggle)
            .children(contents)
    }
}

/// `snapShotAccessibilityDetails`: an element tree as JSON, else the extracted text.
fn accessibility_details(source: &Value) -> Option<(String, bool)> {
    let accessibility = source.get("accessibility");
    if accessibility
        .and_then(|a| a.get("format"))
        .and_then(Value::as_str)
        == Some("element-tree")
    {
        return serde_json::to_string_pretty(accessibility?)
            .ok()
            .map(|json| (json, true));
    }
    let text = match accessibility {
        Some(a) if a.get("format").and_then(Value::as_str) == Some("flat-text") => {
            a.get("text").and_then(Value::as_str)
        }
        _ => source.get("accessibleText").and_then(Value::as_str),
    }?;
    let text = text.trim();
    (!text.is_empty()).then(|| (text.to_owned(), false))
}

/// `Button variant="overlay" size="icon-micro"`.
fn overlay_button(id: &'static str, icon: &'static str, _: &App) -> Stateful<Div> {
    let rest = black().opacity(0.7);
    let hover = black().opacity(0.9);
    div()
        .id(id)
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(rest)
        .text_color(white().opacity(0.65))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(svg().path(icon).size(px(12.)).text_color(white().opacity(0.65)))
}

/// `SnapShotContentsButton` for a capture with nothing readable.
fn snapshot_contents(cx: &App) -> AnyElement {
    let _ = cx;
    Popover::new("viewer-snapshot-contents")
        .appearance(false)
        .anchor(Anchor::BottomCenter)
        .trigger(popup::trigger(
            overlay_button("viewer-snapshot-trigger", "icons/image.svg", cx)
                .tooltip(tip(t("No accessibility data"))),
        ))
        .content(|_, _, cx| {
            let theme = cx.theme();
            popup::surface(cx)
                .w(px(320.))
                .p_4()
                .gap_2()
                .child(
                    div()
                        .tw_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t_jsx("Accessibility data")),
                )
                .child(
                    div()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border.opacity(0.7))
                        .bg(theme.muted.opacity(0.45))
                        .p(px(10.))
                        .tw(12., 16.)
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("The app or capture backend did not provide verified accessibility data.")),
                )
        })
        .into_any_element()
}

/// `OpenMediaLink`: "Open original" for a page's picture, else "Open in browser".
pub fn open_media_link(item: &Item, cx: &App) -> Option<AnyElement> {
    let source = match &item.kind {
        Kind::Image(source) => Some(source.clone()),
        Kind::Video(source) => source.clone(),
        Kind::Diagram(..) => None,
    };
    let original = item.original_url.clone().filter(|url| super::web_url(url));
    if original.is_none() && source.is_none() {
        return None;
    }
    if let (None, Some(store::Source::Url(url))) = (&original, &source)
        && !super::web_url(url)
    {
        return None;
    }
    let label = if original.is_some() {
        "Open original"
    } else {
        "Open in browser"
    };
    let client = crate::state::Stores::get(cx).client.clone();
    Some(
        secondary_button("open-media", Lucide::ExternalLink, t(label), cx)
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                if let Some(url) = &original {
                    cx.open_url(url);
                    return;
                }
                let Some(source) = source.clone() else {
                    return;
                };
                let client = client.clone();
                window
                    .spawn(cx, async move |cx| {
                        if let Some(url) = store::open_url(&source, &client).await {
                            let _ = cx.update(|_, cx| cx.open_url(&url));
                        }
                    })
                    .detach();
            })
            .into_any_element(),
    )
}

/// `Button variant="secondary" size="sm"`.
pub fn secondary_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let secondary = theme.secondary;
    h_flex()
        .id(id.into())
        .flex_none()
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
        .rounded(px(8.))
        .bg(secondary)
        .text_color(theme.secondary_foreground)
        .tw_sm()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |s| s.bg(secondary.opacity(0.9)))
        .child(lucide(icon).size(px(16.)).mx(px(-2.)))
        .child(label.into())
}

/// `Button variant="media-close" size="icon"` and `variant="media-navigation"`.
fn media_button(id: &'static str, icon: Lucide, close: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer();
    if close {
        let hover = black().opacity(0.8);
        base.bg(black().opacity(0.65))
            .border_1()
            .border_color(white().opacity(0.2))
            .text_color(white())
            .hover(move |s| s.bg(hover))
            .child(lucide(icon).size(px(16.)).text_color(white()))
    } else {
        let hover = white().opacity(0.1);
        base.text_color(white().opacity(0.9))
            .hover(move |s| s.bg(hover))
            .child(lucide(icon).size(px(20.)).text_color(white().opacity(0.9)))
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let item = self.item().clone();
        let count = self.preview.items.len();
        let showing_details = self.details.contains(&self.index);
        let content: AnyElement = match &item.kind {
            Kind::Video(Some(source)) => {
                use super::video::{self, Layout, Options};
                let (media_width, max_height, _) = Self::bounds(window);
                let mut options = Options::new(Layout::Within(size(px(media_width), px(max_height))));
                options.autoplay = true;
                options.expanded_states = true;
                options.border = Some(0.7);
                options.original_url = item.original_url.clone();
                let reference = match source {
                    super::Source::Url(url) => super::video_menu::url_reference(url),
                    super::Source::Asset(_) => None,
                };
                options.actions = Some(super::video_menu::Actions::new(item.name.to_string(), reference));
                let key = SharedString::from(format!("viewer-video-{}", self.index));
                video::player(key, source.clone(), item.name.clone(), options, window, cx).into_any_element()
            }
            Kind::Video(None) => self.render_state(Some("Video unavailable"), &item, window, cx),
            _ if showing_details => match item.snapshot.as_ref() {
                Some(snapshot) => self.render_details(snapshot, window, cx),
                None => div().into_any_element(),
            },
            _ if self.failed(window, cx) => {
                let message = if item.original_url.as_deref().is_some_and(super::web_url) {
                    "This image could not be loaded."
                } else {
                    "Image unavailable. The file may have been moved or deleted."
                };
                self.render_state(Some(message), &item, window, cx)
            }
            _ => self.render_image(window, cx),
        };
        let (media_width, _, _) = Self::bounds(window);
        let caption = self.caption(cx);
        let viewport = window.viewport_size();
        let popup = div()
            .id("viewer-popup")
            .relative()
            .w(viewport.width * 0.92)
            .h_full()
            .max_h(viewport.height * 0.92)
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .id("viewer-content")
                    .relative()
                    .max_h_full()
                    .max_w(px(media_width))
                    .items_center()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(content)
                    .child(caption.max_w(px(media_width))),
            )
            .child(
                media_button("viewer-close", Lucide::X, true)
                    .absolute()
                    .top_0()
                    .right_0()
                    .tooltip(tip(t(if matches!(item.kind, Kind::Video(_)) {
                        "Close video preview"
                    } else {
                        "Close image preview"
                    })))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(window, cx);
                    })),
            )
            .when(count > 1, |d| {
                let middle = viewport.height * 0.46 - px(16.);
                d.child(
                    media_button("viewer-previous", Lucide::ChevronLeft, false)
                        .absolute()
                        .left_0()
                        .top(middle.min(viewport.height * 0.46))
                        .tooltip(tip(t("Previous media")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.navigate(-1, cx);
                        })),
                )
                .child(
                    media_button("viewer-next", Lucide::ChevronRight, false)
                        .absolute()
                        .right_0()
                        .top(middle.min(viewport.height * 0.46))
                        .tooltip(tip(t("Next media")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.navigate(1, cx);
                        })),
                )
            });
        div()
            .id("image-viewer")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .bg(black().opacity(0.75))
            .flex()
            .items_center()
            .justify_center()
            .px_4()
            .pt_6()
            .pb_6()
            .on_key_down(cx.listener(Self::on_key))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(popup)
    }
}

#[cfg(test)]
mod tests {
    use super::accessibility_details;
    use serde_json::json;

    #[test]
    fn captures_show_their_tree_as_json_or_their_text() {
        let tree = json!({"accessibility": {"format": "element-tree", "root": {"role": "window", "children": []}}});
        let (content, json) = accessibility_details(&tree).unwrap();
        assert!(json && content.contains("\"role\": \"window\""));
        let flat = json!({"accessibility": {"format": "flat-text", "text": " Hello "}});
        assert_eq!(accessibility_details(&flat), Some(("Hello".into(), false)));
        let legacy = json!({"accessibleText": "Old"});
        assert_eq!(accessibility_details(&legacy), Some(("Old".into(), false)));
        assert_eq!(accessibility_details(&json!({"appName": "X"})), None);
    }
}
