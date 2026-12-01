//! Annotating a page (`PickPreload.ts`'s overlay, `PreviewView`'s `handlePickElement`). Electron
//! draws the overlay inside the live page; a native page can't have GPUI drawn over it on every
//! platform, so the page is captured once and the overlay draws over that frame, asking the
//! page's script what lies under the pointer. The page holds still while it is annotated.

use super::{BrowserEvent, BrowserStore, TabKey};
use crate::model::browser::annotation::{
    self as model, IdSource, Marks, Point as CssPoint, Rect, Region, Segment, Selected, Stroke,
    Submission, Tool,
};
use crate::state::Stores;
use crate::ui::popup;
use crate::ui::widgets::{Typography, tip};
use gpui_kit::component::input::{self, InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// `w-[min(360px,calc(100vw-16px))]`, and the compact editor's height.
const EDITOR_WIDTH: f32 = 360.;
const EDITOR_HEIGHT: f32 = 48.;

pub enum AnnotationEvent {
    /// Cancelled or submitted: the page shows again.
    Done,
}

/// The frame the overlay draws over, and the page as it was then.
struct Frame {
    image: Arc<RenderImage>,
    png: Arc<[u8]>,
    pixels: (u32, u32),
    /// The page's viewport in CSS pixels.
    css: (f64, f64),
    url: String,
    title: String,
}

enum Pending {
    Hover,
    Press { additive: bool },
    Marquee(Rect),
    Details(Submission),
}

pub struct Annotation {
    stores: Stores,
    store: Entity<BrowserStore>,
    key: TabKey,
    capture: Option<u64>,
    begin: Option<u64>,
    png: Option<Arc<Result<Vec<u8>, String>>>,
    info: Option<Value>,
    frame: Option<Frame>,
    tool: Tool,
    marks: Marks,
    hover: Option<Rect>,
    queued_hover: Option<CssPoint>,
    requests: Vec<(u64, Pending)>,
    drag: Option<CssPoint>,
    marquee: Option<Rect>,
    stroke: Option<Stroke>,
    comment: Entity<TextareaState>,
    ids: IdSource,
    submitting: bool,
    editor_shown: bool,
    can_send: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AnnotationEvent> for Annotation {}

fn color_hex(color: Hsla) -> String {
    let rgba = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(rgba.r), byte(rgba.g), byte(rgba.b))
}

fn rect_of(value: &Value) -> Option<Rect> {
    serde_json::from_value(value.clone()).ok()
}

fn selected_of(value: &Value, id: String) -> Option<Selected> {
    Some(Selected {
        id,
        handle: value.get("handle")?.as_u64()?,
        label: value.get("label")?.as_str()?.to_owned(),
        visible: rect_of(value.get("visible")?)?,
        rect: rect_of(value.get("rect")?)?,
    })
}

impl Annotation {
    pub fn new(store: Entity<BrowserStore>, key: TabKey, can_send: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let comment = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 4)
                .submit_on_enter(true)
                .placeholder("Describe the change…")
        });
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.subscribe_in(&store, window, |this, _, event, window, cx| this.store_event(event, window, cx)),
            cx.subscribe_in(&comment, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, secondary } = event
                    && let Some(submission) = model::submission("enter", *secondary, false, false, this.can_send)
                {
                    this.submit(submission, window, cx);
                }
            }),
        ];
        let (capture, begin) = store.update(cx, |store, _| {
            (store.capture(&key), store.call(&key, "begin", json!([])))
        });
        window.focus(&focus, cx);
        Self {
            stores: Stores::get(cx),
            store,
            key,
            capture,
            begin,
            png: None,
            info: None,
            frame: None,
            tool: Tool::Select,
            marks: Marks::default(),
            hover: None,
            queued_hover: None,
            requests: Vec::new(),
            drag: None,
            marquee: None,
            stroke: None,
            comment,
            ids: IdSource::new(),
            submitting: false,
            editor_shown: false,
            can_send,
            bounds: Rc::new(Cell::new(Bounds::default())),
            focus,
            _subscriptions: subscriptions,
        }
    }

    /// Until the frame is in, the page itself shows, so it is captured as it is on screen.
    pub fn has_frame(&self) -> bool {
        self.frame.is_some()
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        let key = self.key.clone();
        self.store.update(cx, |store, _| store.call(&key, "end", json!([])));
        cx.emit(AnnotationEvent::Done);
    }

    fn fail(&mut self, title: &'static str, cx: &mut Context<Self>) {
        self.stores.show_toast(crate::model::toast::Toast::error(title), cx);
        self.cancel(cx);
    }

    fn store_event(&mut self, event: &BrowserEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            BrowserEvent::Captured(key, id, png) if *key == self.key && Some(*id) == self.capture => {
                self.capture = None;
                self.png = Some(png.clone());
                self.ready(cx);
            }
            BrowserEvent::Returned(key, id, value) if *key == self.key => {
                if Some(*id) == self.begin {
                    self.begin = None;
                    self.info = Some(value.clone());
                    self.ready(cx);
                    return;
                }
                let Some(index) = self.requests.iter().position(|(r, _)| r == id) else {
                    return;
                };
                let (_, pending) = self.requests.remove(index);
                self.answered(pending, value, window, cx);
            }
            _ => {}
        }
    }

    /// The frame and the page's size are both in: decode the frame once, off the UI thread.
    fn ready(&mut self, cx: &mut Context<Self>) {
        let (Some(png), Some(info)) = (self.png.clone(), self.info.clone()) else {
            return;
        };
        let Ok(bytes) = png.as_ref().clone() else {
            return self.fail("Could not capture the page", cx);
        };
        let number = |key: &str| info.get(key).and_then(Value::as_f64).unwrap_or(0.);
        let css = (number("width"), number("height"));
        if css.0 <= 0. || css.1 <= 0. {
            return self.fail("Could not capture the page", cx);
        }
        let text = |key: &str| info.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let (url, title) = (text("url"), text("title"));
        let png: Arc<[u8]> = Arc::from(bytes);
        let decode = png.clone();
        let task = cx.background_executor().spawn(async move { bgra(&decode) });
        cx.spawn(async move |this, cx| {
            let decoded = task.await;
            let _ = this.update(cx, |this, cx| match decoded {
                Some((image, pixels)) => {
                    this.frame = Some(Frame { image, png, pixels, css, url, title });
                    cx.notify();
                }
                None => this.fail("Could not capture the page", cx),
            });
        })
        .detach();
    }

    fn call(&mut self, name: &'static str, args: Value, pending: Pending, cx: &mut Context<Self>) -> bool {
        let key = self.key.clone();
        match self.store.update(cx, |store, _| store.call(&key, name, args)) {
            Some(id) => {
                self.requests.push((id, pending));
                true
            }
            None => false,
        }
    }

    fn answered(&mut self, pending: Pending, value: &Value, window: &mut Window, cx: &mut Context<Self>) {
        match pending {
            Pending::Hover => {
                self.hover = (self.tool == Tool::Select && self.drag.is_none())
                    .then(|| value.get("visible").and_then(rect_of))
                    .flatten();
                if let Some(point) = self.queued_hover.take() {
                    self.request_hover(point, cx);
                }
            }
            Pending::Press { additive } => {
                let id = self.ids.next("element");
                if let Some(selected) = selected_of(value, id) {
                    self.marks.toggle(selected, additive);
                }
            }
            Pending::Marquee(rect) => {
                let found: Vec<Selected> = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| selected_of(v, self.ids.next("element")))
                    .collect();
                if found.is_empty() {
                    let id = self.ids.next("region");
                    self.marks.regions.push(Region { id, rect });
                } else {
                    for selected in found {
                        self.marks.add(selected);
                    }
                }
            }
            Pending::Details(submission) => {
                let elements: Vec<Value> = value.as_array().cloned().unwrap_or_default();
                self.finish(submission, elements, window, cx);
                return;
            }
        }
        self.shown_editor(window, cx);
        cx.notify();
    }

    /// `updateStatus`: the comment field takes the keyboard when the first mark appears.
    fn shown_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.marks.is_empty() && !self.editor_shown {
            self.editor_shown = true;
            let focus = self.comment.focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    fn request_hover(&mut self, point: CssPoint, cx: &mut Context<Self>) {
        if self.requests.iter().any(|(_, p)| matches!(p, Pending::Hover)) {
            self.queued_hover = Some(point);
            return;
        }
        self.call("at", json!([point.x, point.y]), Pending::Hover, cx);
    }

    /// The overlay's position in page CSS pixels.
    fn to_css(&self, position: Point<Pixels>) -> Option<CssPoint> {
        let frame = self.frame.as_ref()?;
        let bounds = self.bounds.get();
        let width = f64::from(f32::from(bounds.size.width));
        if width <= 0. {
            return None;
        }
        let scale = frame.css.0 / width;
        Some(CssPoint {
            x: f64::from(f32::from(position.x - bounds.origin.x)) * scale,
            y: f64::from(f32::from(position.y - bounds.origin.y)) * scale,
        })
    }

    fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.tool = tool;
        if tool != Tool::Select {
            self.hover = None;
        }
        if tool != Tool::Marquee {
            self.marquee = None;
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(point) = self.to_css(event.position) else { return };
        match (self.tool, self.drag) {
            (Tool::Select, None) => self.request_hover(point, cx),
            (Tool::Marquee, Some(start)) => {
                self.marquee = Some(model::normalize_rect(start, point));
                cx.notify();
            }
            (Tool::Draw, Some(_)) => {
                if let Some(stroke) = &mut self.stroke {
                    stroke.add(point);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A press on the page leaves the comment field its keyboard, as the overlay's
        // `preventDefault` does.
        if !self.comment.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let Some(point) = self.to_css(event.position) else { return };
        match self.tool {
            Tool::Select => {
                self.call(
                    "at",
                    json!([point.x, point.y]),
                    Pending::Press { additive: event.modifiers.shift },
                    cx,
                );
            }
            Tool::Erase => {
                if self.marks.erase_at(point.x, point.y) {
                    cx.notify();
                }
            }
            Tool::Marquee => self.drag = Some(point),
            Tool::Draw => {
                self.drag = Some(point);
                let color = color_hex(cx.theme().primary);
                self.stroke = Some(Stroke::start(self.ids.next("stroke"), color, point));
            }
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self.drag.take() else { return };
        let point = self.to_css(event.position).unwrap_or(start);
        match self.tool {
            Tool::Marquee => {
                self.marquee = None;
                let rect = model::normalize_rect(start, point);
                if model::usable(&rect) {
                    self.call(
                        "within",
                        json!([rect.x, rect.y, rect.width, rect.height]),
                        Pending::Marquee(rect),
                        cx,
                    );
                }
            }
            Tool::Draw => {
                if let Some(stroke) = self.stroke.take()
                    && stroke.points.len() > 1
                {
                    self.marks.strokes.push(stroke);
                }
            }
            _ => {}
        }
        self.shown_editor(window, cx);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            self.cancel(cx);
            return;
        }
        if self.comment.focus_handle(cx).is_focused(window) {
            return;
        }
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt {
            return;
        }
        if let Some(tool) = model::tool_for_key(&event.keystroke.key) {
            cx.stop_propagation();
            self.set_tool(tool, cx);
        }
    }

    /// `submitAnnotation`: the elements' details from the page, then the cropped screenshot.
    fn submit(&mut self, submission: Submission, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting || self.marks.is_empty() || self.frame.is_none() {
            return;
        }
        let submission = if submission == Submission::Send && !self.can_send {
            Submission::Attach
        } else {
            submission
        };
        self.submitting = true;
        let handles: Vec<u64> = self.marks.selected.iter().map(|s| s.handle).collect();
        if handles.is_empty() {
            self.finish(submission, Vec::new(), window, cx);
        } else if !self.call("details", json!([handles]), Pending::Details(submission), cx) {
            self.cancel(cx);
        }
        cx.notify();
    }

    fn finish(&mut self, submission: Submission, details: Vec<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = &self.frame else { return };
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let elements: Vec<Value> = self
            .marks
            .selected
            .iter()
            .enumerate()
            .map(|(index, _)| {
                model::picked_element(details.get(index).unwrap_or(&Value::Null), &frame.url, &frame.title, &now)
            })
            .collect();
        let id = self.ids.next("annotation");
        let comment = self.comment.read(cx).value().to_string();
        let (crop_rect, targets) = self.marks.screenshot_rect();
        let scale = f64::from(frame.pixels.0) / frame.css.0;
        let crop = model::crop(frame.pixels, crop_rect, scale, &targets);
        let marks_svg = marks_svg(&self.marks, color_hex(cx.theme().primary), color_hex(cx.theme().primary_foreground));
        let png = frame.png.clone();
        let encode = cx.background_executor().spawn(async move {
            let crop = crop?;
            screenshot(&png, crop, scale, &marks_svg)
        });
        let url = frame.url.clone();
        let title = frame.title.clone();
        let thread_id = self.key.0.clone();
        let marks = std::mem::take(&mut self.marks);
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let shot = encode.await;
            let screenshot = shot.as_ref().map(|(_, width, height)| {
                json!({"dataUrl": "", "width": width, "height": height, "cropRect": crop_rect})
            });
            let annotation = model::payload(&id, (&url, &title), &comment, &marks, &elements, screenshot, &now);
            let _ = cx.update_window(window_handle, |_, window, cx| {
                if shot.is_none() {
                    let stores = Stores::get(cx);
                    stores.show_toast(
                        crate::model::toast::Toast::error(crate::i18n::t("Could not capture the picked element"))
                            .description(crate::i18n::t("The annotation was kept without the screenshot."))
                            .stacked(),
                        cx,
                    );
                }
                if let Some(composer) = crate::ui::composer::ComposerView::main(cx) {
                    composer.update(cx, |composer, cx| {
                        composer.attach_preview_annotation(
                            &thread_id,
                            &annotation,
                            shot.map(|(png, _, _)| png),
                            submission == Submission::Send,
                            window,
                            cx,
                        )
                    });
                }
            });
            let _ = this.update(cx, |this, cx| this.cancel(cx));
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let primary = theme.primary;
        let hover = theme.accent;
        h_flex()
            .id("annotation-toolbar")
            .absolute()
            .top(px(10.))
            .left(relative(0.5))
            .child(
                h_flex()
                    .relative()
                    .left(relative(-0.5))
                    .gap(px(2.))
                    .p_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(popup::glass(cx))
                    .shadow_lg()
                    .occlude()
                    .children(model::TOOLS.map(|(tool, label, title)| {
                        let active = self.tool == tool;
                        div()
                            .id(SharedString::from(format!("annotation-tool-{label}")))
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer()
                            .text_color(if active { primary } else { theme.foreground })
                            .when(active, |d| d.bg(primary.opacity(0.1)))
                            .hover(move |s| s.bg(hover))
                            .tooltip(tip(title))
                            .on_click(cx.listener(move |this, _, _, cx| this.set_tool(tool, cx)))
                            .child(label)
                    })),
            )
            .into_any_element()
    }

    fn render_editor(&self, overlay: (f32, f32), cx: &mut Context<Self>) -> Option<AnyElement> {
        let bounds = self.marks.bounds()?;
        let theme = cx.theme().clone();
        let frame = self.frame.as_ref()?;
        let scale = f64::from(overlay.0) / frame.css.0;
        let width = EDITOR_WIDTH.min(overlay.0 - 16.);
        let to_overlay = |r: Rect| Rect {
            x: r.x * scale,
            y: r.y * scale,
            width: r.width * scale,
            height: r.height * scale,
        };
        let (left, top) = model::compact_editor_position(
            to_overlay(bounds),
            (f64::from(width), f64::from(EDITOR_HEIGHT)),
            (f64::from(overlay.0), f64::from(overlay.1)),
        );
        let primary = theme.primary;
        let title = if self.can_send {
            "Attach annotation and screenshot (Enter). Send with Cmd/Ctrl+Enter."
        } else {
            "Attach annotation and screenshot (Enter)"
        };
        let attach = div()
            .id("annotation-attach")
            .h(px(32.))
            .px_3()
            .flex_none()
            .flex()
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(primary)
            .bg(primary)
            .text_color(theme.primary_foreground)
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .shadow_sm()
            .tooltip(tip(title))
            .map(|d| {
                if self.submitting {
                    d.opacity(0.6).child("Capturing…")
                } else {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(primary.opacity(0.9)))
                        .on_click(cx.listener(|this, _, window, cx| this.submit(Submission::Attach, window, cx)))
                        .child("Attach")
                }
            });
        Some(
            v_flex()
                .id("annotation-editor")
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .w(px(width))
                .overflow_hidden()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border)
                .bg(popup::glass(cx))
                .shadow_2xl()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .p_2()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .py(px(6.))
                                .tw_sm()
                                .child(Textarea::new(&self.comment).appearance(false)),
                        )
                        .child(attach),
                )
                .capture_action(cx.listener(|this, _: &input::Escape, _, cx| this.cancel(cx)))
                .into_any_element(),
        )
    }
}

/// A PNG's pixels in the BGRA GPUI paints.
fn bgra(png: &[u8]) -> Option<(Arc<RenderImage>, (u32, u32))> {
    let mut pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    let size = pixels.dimensions();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some((Arc::new(RenderImage::new([image::Frame::new(pixels)])), size))
}

/// The marks the screenshot keeps, as Electron's capture shows them: outlines with their labels,
/// regions, and strokes, in page CSS pixels.
fn marks_svg(marks: &Marks, primary: String, foreground: String) -> String {
    let mut body = String::new();
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    for region in &marks.regions {
        let r = region.rect;
        body.push_str(&format!(
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="3" fill="{primary}" fill-opacity="0.06" stroke="{primary}" stroke-width="2"/>"#,
            r.x + 1., r.y + 1., (r.width - 2.).max(0.), (r.height - 2.).max(0.)
        ));
    }
    for stroke in &marks.strokes {
        let mut d = String::new();
        for segment in stroke.curve() {
            match segment {
                Segment::Move(p) => d.push_str(&format!("M {} {}", p.x, p.y)),
                Segment::Quad(c, p) => d.push_str(&format!(" Q {} {} {} {}", c.x, c.y, p.x, p.y)),
                Segment::Line(p) => d.push_str(&format!(" L {} {}", p.x, p.y)),
            }
        }
        body.push_str(&format!(
            r#"<path d="{d}" fill="none" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            stroke.color, stroke.width
        ));
    }
    for selected in &marks.selected {
        let r = selected.visible;
        if r.width <= 0. || r.height <= 0. {
            continue;
        }
        body.push_str(&format!(
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="3" fill="{primary}" fill-opacity="0.1" stroke="{primary}" stroke-width="2"/>"#,
            r.x + 1., r.y + 1., (r.width - 2.).max(0.), (r.height - 2.).max(0.)
        ));
        let (x, y) = (r.x.max(4.), (r.y - 22.).max(4.));
        let width = (selected.label.chars().count() as f64 * 7. + 16.).min(280.);
        body.push_str(&format!(
            r#"<rect x="{x}" y="{y}" width="{width}" height="20" rx="6" fill="{primary}"/><text x="{}" y="{}" font-family="Inter" font-size="12" font-weight="600" fill="{foreground}">{}</text>"#,
            x + 8., y + 14., escape(&selected.label)
        ));
    }
    body
}

/// The device-pixel crop of the frame with the marks drawn over it, as PNG.
fn screenshot(png: &[u8], (x, y, width, height): (u32, u32, u32, u32), scale: f64, marks: &str) -> Option<(Vec<u8>, u32, u32)> {
    use resvg::{tiny_skia, usvg};
    let full = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    let cropped = image::imageops::crop_imm(&full, x, y, width, height).to_image();
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    for (pixel, source) in pixmap.pixels_mut().iter_mut().zip(cropped.pixels()) {
        let [r, g, b, a] = source.0;
        *pixel = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{marks}</svg>"#
    );
    if let Ok(tree) = usvg::Tree::from_str(&svg, svg_options()) {
        let (scale, x, y) = (scale as f32, x as f32, y as f32);
        let transform = tiny_skia::Transform::from_row(scale, 0., 0., scale, -x, -y);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
    }
    let rgba: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    let png = crate::ui::right_panel::webview::encode_png(rgba, width, height).ok()?;
    Some((png, width, height))
}

/// Labels draw in the app's Inter, loaded once.
fn svg_options() -> &'static resvg::usvg::Options<'static> {
    static OPTIONS: std::sync::OnceLock<resvg::usvg::Options<'static>> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        for font in crate::assets::FONTS {
            db.load_font_data(font.to_vec());
        }
        resvg::usvg::Options {
            font_family: "Inter".into(),
            fontdb: Arc::new(db),
            ..Default::default()
        }
    })
}

impl Focusable for Annotation {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Annotation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let primary = theme.primary;
        let bounds = self.bounds.clone();
        let measured = self.bounds.get().size;
        let overlay = (f32::from(measured.width), f32::from(measured.height));
        let scale = self
            .frame
            .as_ref()
            .map_or(1., |frame| f64::from(overlay.0) / frame.css.0) as f32;
        let place = |rect: Rect| {
            div()
                .absolute()
                .left(px(rect.x as f32 * scale))
                .top(px(rect.y as f32 * scale))
                .w(px(rect.width as f32 * scale))
                .h(px(rect.height as f32 * scale))
        };
        let boxed = |rect: Rect, fill: f32| {
            place(rect)
                .rounded(px(3.))
                .border_2()
                .border_color(primary)
                .bg(primary.opacity(fill))
        };
        let mut marks: Vec<AnyElement> = Vec::new();
        for region in &self.marks.regions {
            marks.push(boxed(region.rect, 0.06).into_any_element());
        }
        for selected in &self.marks.selected {
            let r = selected.visible;
            if r.width <= 0. || r.height <= 0. {
                continue;
            }
            marks.push(boxed(r, 0.1).into_any_element());
            marks.push(
                div()
                    .absolute()
                    .left(px((r.x as f32 * scale).max(4.)))
                    .top(px((r.y as f32 * scale - 22.).max(4.)))
                    .max_w(px(280.))
                    .overflow_hidden()
                    .rounded(px(6.))
                    .bg(primary)
                    .px_2()
                    .py_1()
                    .tw_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.primary_foreground)
                    .shadow_md()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(selected.label.clone())
                    .into_any_element(),
            );
        }
        if let Some(hover) = self.hover.filter(|_| self.tool == Tool::Select) {
            marks.push(boxed(hover, 0.1).into_any_element());
        }
        if let Some(marquee) = self.marquee {
            marks.push(boxed(marquee, 0.1).into_any_element());
        }
        let strokes: Vec<Stroke> = self
            .marks
            .strokes
            .iter()
            .cloned()
            .chain(self.stroke.clone())
            .collect();
        let stroke_layer = (!strokes.is_empty()).then(|| {
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    for stroke in &strokes {
                        let at = |p: CssPoint| point(bounds.origin.x + px(p.x as f32 * scale), bounds.origin.y + px(p.y as f32 * scale));
                        let mut builder = PathBuilder::stroke(px(stroke.width as f32 * scale)).with_style(PathStyle::Stroke(StrokeOptions {
                            line_width: stroke.width as f32 * scale,
                            line_cap: LineCap::Round,
                            line_join: LineJoin::Round,
                            miter_limit: 4.,
                        }));
                        for segment in stroke.curve() {
                            match segment {
                                Segment::Move(p) => builder.move_to(at(p)),
                                Segment::Quad(c, p) => builder.curve_to(at(p), at(c)),
                                Segment::Line(p) => builder.line_to(at(p)),
                            }
                        }
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, primary);
                        }
                    }
                },
            )
            .absolute()
            .inset_0()
        });
        let frame = self.frame.as_ref().map(|frame| {
            img(frame.image.clone())
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Fill)
        });
        let measure = canvas(
            move |b, _, _| bounds.set(b),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let ready = self.frame.is_some();
        let editor = if ready { self.render_editor(overlay, cx) } else { None };
        div()
            .id("preview-annotation")
            .track_focus(&self.focus)
            .key_context("PreviewAnnotation")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(white())
            .cursor(CursorStyle::Crosshair)
            .on_key_down(cx.listener(|this, event, window, cx| this.key_down(event, window, cx)))
            .on_mouse_move(cx.listener(|this, event, _, cx| this.mouse_move(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event, window, cx| this.mouse_down(event, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event, window, cx| this.mouse_up(event, window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, event, window, cx| this.mouse_up(event, window, cx)))
            .capture_action(cx.listener(|this, _: &input::Escape, _, cx| this.cancel(cx)))
            .child(measure)
            .children(frame)
            .children(marks)
            .children(stroke_layer)
            .when(ready, |d| d.child(self.render_toolbar(cx)))
            .children(editor)
    }
}

#[cfg(test)]
mod tests {
    use super::{CssPoint, Marks, Rect, Selected, Stroke, marks_svg, model, screenshot};

    fn page(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 255, 255, 255]));
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    #[test]
    fn the_screenshot_is_the_crop_with_the_marks_drawn_in_device_pixels() {
        let mut marks = Marks::default();
        let rect = Rect { x: 40., y: 40., width: 100., height: 50. };
        marks.selected.push(Selected {
            id: "element_1".into(),
            handle: 0,
            label: "button.primary".into(),
            visible: rect,
            rect,
        });
        let mut stroke = Stroke::start("stroke_1".into(), "#2563eb".into(), CssPoint { x: 60., y: 120. });
        stroke.add(CssPoint { x: 120., y: 140. });
        marks.strokes.push(stroke);
        let (crop_rect, targets) = marks.screenshot_rect();
        // A 2x capture of a 400x300 page.
        let crop = model::crop((800, 600), crop_rect, 2., &targets).unwrap();
        assert_eq!(crop, (40, 40, 280, 294));
        let svg = marks_svg(&marks, "#2563eb".into(), "#ffffff".into());
        let (png, width, height) = screenshot(&page(800, 600), crop, 2., &svg).unwrap();
        assert_eq!((width, height), (280, 294));
        let image = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(image.dimensions(), (280, 294));
        // The outline's left edge: page x 41 is device x 82, 42 into the crop.
        let edge = image.get_pixel(42, 100).0;
        assert!(edge[2] > 200 && edge[0] < 80, "outline is primary: {edge:?}");
        // Inside the box, the 10% fill over white.
        let fill = image.get_pixel(150, 130).0;
        assert!(fill[0] < 255 && fill[0] > 200, "fill is a light tint: {fill:?}");
        // Outside every mark, the page.
        assert_eq!(image.get_pixel(270, 280).0, [255, 255, 255, 255]);
    }
}
