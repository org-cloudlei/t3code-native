//! Annotating a page (`PickPreload.ts`'s overlay, `PreviewView`'s `handlePickElement`). Electron
//! draws the overlay inside the live page; a native page can't have GPUI drawn over it on every
//! platform, so the overlay draws over a capture of the page and asks the page's script what lies
//! under the pointer. The page stays live under the overlay (out of sight beyond the window's
//! edge where it is a child window): the wheel scrolls it and the style editor restyles it, and
//! each change is captured again.

use super::{BrowserEvent, BrowserStore, TabKey};
use crate::model::browser::annotation::{
    self as model, IdSource, Marks, Point as CssPoint, Rect, Region, Segment, Selected, StyleChange,
    Stroke, Submission, Tool,
};
use crate::state::Stores;
use crate::ui::popup;
use crate::ui::widgets::{Typography, tip};
use gpui_kit::component::input::{self, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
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
    /// The selected elements' rects after the page changed.
    Rects,
    /// A style set on these targets, answered with each one's value before.
    Style { targets: Vec<String>, property: &'static str, value: String },
    /// The first selected element's computed style, for the editor's fields.
    Computed,
    Scroll,
}

/// The style editor's text fields (`createField`), in the panel's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    FontSize,
    LineHeight,
    TextColor,
    Background,
    Radius,
    BorderColor,
    BorderWidth,
    Width,
    Height,
    Padding,
    Margin,
    Gap,
}

const FIELDS: [Field; 12] = [
    Field::FontSize,
    Field::LineHeight,
    Field::TextColor,
    Field::Background,
    Field::Radius,
    Field::BorderColor,
    Field::BorderWidth,
    Field::Width,
    Field::Height,
    Field::Padding,
    Field::Margin,
    Field::Gap,
];

impl Field {
    /// The color rows' property and swatch slot.
    fn color(self) -> Option<(&'static str, usize)> {
        match self {
            Field::TextColor => Some(("color", 0)),
            Field::Background => Some(("background-color", 1)),
            Field::BorderColor => Some(("border-color", 2)),
            _ => None,
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Field::FontSize => "16",
            Field::LineHeight => "normal / 1.4",
            Field::Radius | Field::BorderWidth => "0",
            Field::Width | Field::Height => "auto",
            Field::Padding | Field::Margin => "0 0 0 0",
            Field::Gap => "0px",
            Field::TextColor | Field::Background | Field::BorderColor => "",
        }
    }

    /// Number inputs apply as they're typed (`input`); the rest once committed (`change`).
    fn live(self) -> bool {
        matches!(self, Field::FontSize | Field::Radius | Field::BorderWidth | Field::Width | Field::Height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Select {
    Family,
    Weight,
}

/// The expanded editor's style panel (`stylePanel`).
struct StylePanel {
    inputs: Vec<(Field, Entity<InputState>)>,
    font_family: String,
    font_weight: String,
    /// The color inputs' own values, which the computed style doesn't set.
    swatches: [String; 3],
    opacity: f64,
    aspect_locked: bool,
    aspect_ratio: f64,
    select: Option<Select>,
    /// The swatch whose picker is open, and the color it holds.
    picker: Option<(usize, crate::ui::settings::theme_editor::picker::Hsv)>,
    /// Fields being filled from the page, whose change events aren't edits.
    syncing: bool,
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
    /// A capture was asked for while one was in flight.
    stale: bool,
    /// The pointer's last place over the page, hovered again once the page moves.
    pointer: Option<CssPoint>,
    /// Wheel movement not yet sent to the page, and whether a scroll is in flight.
    scroll: (f64, f64),
    scrolling: bool,
    style_changes: Vec<StyleChange>,
    style: StylePanel,
    /// The editor's expanded state (`editorExpanded`), where it was put, and a drag of it.
    expanded: bool,
    editor_position: Option<(f32, f32)>,
    editor_drag: Option<Point<Pixels>>,
    editor_bounds: Rc<Cell<Bounds<Pixels>>>,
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
        let mut subscriptions = subscriptions;
        let inputs = FIELDS
            .into_iter()
            .map(|field| {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(field.placeholder()));
                subscriptions.push(cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
                    this.field_event(field, input, event, window, cx)
                }));
                (field, input)
            })
            .collect();
        let style = StylePanel {
            inputs,
            font_family: "inherit".into(),
            font_weight: "300".into(),
            swatches: std::array::from_fn(|_| "#000000".into()),
            opacity: 1.,
            aspect_locked: true,
            aspect_ratio: 1.,
            select: None,
            picker: None,
            syncing: false,
        };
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
            stale: false,
            pointer: None,
            scroll: (0., 0.),
            scrolling: false,
            style_changes: Vec::new(),
            style,
            expanded: false,
            editor_position: None,
            editor_drag: None,
            editor_bounds: Rc::new(Cell::new(Bounds::default())),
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
                if self.frame.is_some() {
                    self.recaptured(png.clone(), cx);
                } else {
                    self.png = Some(png.clone());
                    self.ready(cx);
                }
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

    /// The page changed under the overlay: capture it again, and measure the selection again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let handles = self.handles();
        if !handles.is_empty() {
            self.call("rects", json!([handles]), Pending::Rects, cx);
        }
        if self.capture.is_some() {
            self.stale = true;
            return;
        }
        let key = self.key.clone();
        self.capture = self.store.update(cx, |store, _| store.capture(&key));
    }

    /// A newer frame of the page, decoded off the UI thread; one asked for meanwhile follows it.
    fn recaptured(&mut self, png: Arc<Result<Vec<u8>, String>>, cx: &mut Context<Self>) {
        let Ok(bytes) = png.as_ref().clone() else {
            return;
        };
        let png: Arc<[u8]> = Arc::from(bytes);
        let decode = png.clone();
        let task = cx.background_executor().spawn(async move { bgra(&decode) });
        cx.spawn(async move |this, cx| {
            let decoded = task.await;
            let _ = this.update(cx, |this, cx| {
                if let (Some((image, pixels)), Some(frame)) = (decoded, this.frame.as_mut()) {
                    let old = std::mem::replace(&mut frame.image, image);
                    frame.png = png;
                    frame.pixels = pixels;
                    cx.drop_image(old, None);
                }
                if std::mem::take(&mut this.stale) {
                    let key = this.key.clone();
                    this.capture = this.store.update(cx, |store, _| store.capture(&key));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handles(&self) -> Vec<u64> {
        self.marks.selected.iter().map(|s| s.handle).collect()
    }

    /// `removeSelected` for what a press or an erase dropped: its styles go back, and so do
    /// its changes.
    fn dropped(&mut self, before: &[Selected], cx: &mut Context<Self>) {
        let gone: Vec<&Selected> = before
            .iter()
            .filter(|old| !self.marks.selected.iter().any(|s| s.handle == old.handle))
            .collect();
        if gone.is_empty() {
            return;
        }
        let restyled = gone
            .iter()
            .any(|old| self.style_changes.iter().any(|c| c.target_id == old.id));
        for old in &gone {
            let (handle, id) = (old.handle, old.id.clone());
            self.style_changes.retain(|change| change.target_id != id);
            let key = self.key.clone();
            self.store.update(cx, |store, _| store.call(&key, "restore", json!([handle])));
        }
        if restyled {
            self.refresh(cx);
        }
    }

    /// `syncStyleControls`, while the panel shows.
    fn sync_style(&mut self, cx: &mut Context<Self>) {
        if let Some(first) = self.marks.selected.first().filter(|_| self.expanded) {
            let handle = first.handle;
            self.call("computed", json!([handle]), Pending::Computed, cx);
        }
    }

    /// `setStyleForSelected`.
    fn set_style(&mut self, property: &'static str, value: String, cx: &mut Context<Self>) {
        let handles = self.handles();
        if handles.is_empty() {
            return;
        }
        let targets = self.marks.selected.iter().map(|s| s.id.clone()).collect();
        self.call(
            "style",
            json!([handles, property, value]),
            Pending::Style { targets, property, value },
            cx,
        );
    }

    fn field_input(&self, field: Field) -> Option<Entity<InputState>> {
        self.style.inputs.iter().find(|(f, _)| *f == field).map(|(_, input)| input.clone())
    }

    fn set_field(&mut self, field: Field, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.field_input(field)
            && input.read(cx).value().as_ref() != text
        {
            self.style.syncing = true;
            input.update(cx, |input, cx| input.set_value(text, window, cx));
            self.style.syncing = false;
        }
    }

    fn field_event(&mut self, field: Field, input: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.style.syncing {
            return;
        }
        let commit = match event {
            InputEvent::Change => field.live(),
            InputEvent::PressEnter { .. } | InputEvent::Blur => !field.live(),
            InputEvent::Focus => false,
        };
        if !commit {
            return;
        }
        let text = input.read(cx).value().trim().to_owned();
        let number = text.parse::<f64>().ok().filter(|n| n.is_finite());
        match field {
            Field::FontSize => {
                if !text.is_empty() && number.is_some() {
                    self.set_style("font-size", format!("{text}px"), cx);
                }
            }
            Field::Radius => {
                if !text.is_empty() && number.is_some() {
                    self.set_style("border-radius", format!("{text}px"), cx);
                }
            }
            Field::BorderWidth => {
                if !text.is_empty() && number.is_some() {
                    self.set_style("border-style", "solid".into(), cx);
                    self.set_style("border-width", format!("{text}px"), cx);
                }
            }
            Field::Width | Field::Height => {
                let Some(typed) = number.filter(|n| *n > 0.) else { return };
                let is_width = field == Field::Width;
                let (property, other, other_property) = if is_width {
                    ("width", Field::Height, "height")
                } else {
                    ("height", Field::Width, "width")
                };
                self.set_style(property, format!("{}px", js_number(typed)), cx);
                if self.style.aspect_locked
                    && let Some(side) = model::locked_side(typed, self.style.aspect_ratio, is_width)
                {
                    self.set_field(other, side.to_string(), window, cx);
                    self.set_style(other_property, format!("{side}px"), cx);
                }
            }
            Field::TextColor | Field::Background | Field::BorderColor => {
                let Some((property, slot)) = field.color() else { return };
                if text.is_empty() {
                    return;
                }
                if crate::ui::settings::theme_editor::picker::is_hex6(&text) {
                    self.style.swatches[slot] = text.to_lowercase();
                }
                self.set_style(property, text, cx);
            }
            Field::LineHeight | Field::Padding | Field::Margin | Field::Gap => {
                if text.is_empty() {
                    return;
                }
                let property = match field {
                    Field::LineHeight => "line-height",
                    Field::Padding => "padding",
                    Field::Margin => "margin",
                    _ => "gap",
                };
                self.set_style(property, text, cx);
            }
        }
        cx.notify();
    }

    /// The color input's value, as the swatch's picker drags it.
    fn pick_color(&mut self, slot: usize, hsv: crate::ui::settings::theme_editor::picker::Hsv, window: &mut Window, cx: &mut Context<Self>) {
        let hex = crate::ui::settings::theme_editor::picker::hsv_to_hex(hsv);
        self.style.picker = Some((slot, hsv));
        if self.style.swatches[slot] == hex {
            cx.notify();
            return;
        }
        self.style.swatches[slot] = hex.clone();
        let (field, property) = match slot {
            0 => (Field::TextColor, "color"),
            1 => (Field::Background, "background-color"),
            _ => (Field::BorderColor, "border-color"),
        };
        self.set_field(field, hex.clone(), window, cx);
        self.set_style(property, hex, cx);
        cx.notify();
    }

    /// The adjust button: the style panel opens with the editor where it is, which then stays put
    /// and drags by its handle.
    fn toggle_expanded(&mut self, cx: &mut Context<Self>) {
        if self.marks.selected.is_empty() {
            return;
        }
        self.expanded = !self.expanded;
        self.style.select = None;
        self.style.picker = None;
        if self.expanded {
            let bounds = self.editor_bounds.get();
            let overlay = self.bounds.get();
            self.editor_position = Some((
                f32::from(bounds.origin.x - overlay.origin.x),
                f32::from(bounds.origin.y - overlay.origin.y),
            ));
            self.sync_style(cx);
        } else {
            self.editor_position = None;
        }
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(frame) = &self.frame else { return };
        let width = f64::from(f32::from(self.bounds.get().size.width));
        if width <= 0. {
            return;
        }
        let scale = frame.css.0 / width;
        // Chromium scrolls 100px a notch, three lines.
        let delta = event.delta.pixel_delta(px(100. / 3.));
        self.scroll.0 -= f64::from(f32::from(delta.x)) * scale;
        self.scroll.1 -= f64::from(f32::from(delta.y)) * scale;
        if let Some(point) = self.to_css(event.position) {
            self.pointer = Some(point);
        }
        self.send_scroll(cx);
    }

    fn send_scroll(&mut self, cx: &mut Context<Self>) {
        let (dx, dy) = std::mem::take(&mut self.scroll);
        if self.scrolling || (dx == 0. && dy == 0.) {
            self.scroll.0 += dx;
            self.scroll.1 += dy;
            return;
        }
        let at = self.pointer.unwrap_or(CssPoint { x: 0., y: 0. });
        self.scrolling = self.call("scroll", json!([at.x, at.y, dx, dy]), Pending::Scroll, cx);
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
                    let before = self.marks.selected.clone();
                    self.marks.toggle(selected, additive);
                    self.dropped(&before, cx);
                    self.sync_style(cx);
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
                    self.sync_style(cx);
                }
            }
            Pending::Details(submission) => {
                let elements: Vec<Value> = value.as_array().cloned().unwrap_or_default();
                self.finish(submission, elements, window, cx);
                return;
            }
            Pending::Rects => {
                let reports = value.as_array().cloned().unwrap_or_default();
                for (selected, report) in self.marks.selected.iter_mut().zip(reports) {
                    match (report.get("visible").and_then(rect_of), report.get("rect").and_then(rect_of)) {
                        (Some(visible), Some(rect)) => {
                            selected.visible = visible;
                            selected.rect = rect;
                        }
                        // Detached, it no longer shows where it was.
                        _ => {
                            selected.visible = Rect::default();
                            selected.rect = Rect::default();
                        }
                    }
                }
            }
            Pending::Style { targets, property, value: style } => {
                let previous = value.as_array().cloned().unwrap_or_default();
                for (target, before) in targets.iter().zip(previous) {
                    if let Some(before) = before.as_str() {
                        model::record_style_change(&mut self.style_changes, target, property, before, &style);
                    }
                }
                self.refresh(cx);
            }
            Pending::Computed => {
                if let Some(fields) = model::style_fields(value) {
                    self.fill_style(fields, window, cx);
                }
            }
            Pending::Scroll => {
                self.scrolling = false;
                self.hover = None;
                self.refresh(cx);
                if let Some(point) = self.pointer.filter(|_| self.tool == Tool::Select && self.drag.is_none()) {
                    self.request_hover(point, cx);
                }
                self.send_scroll(cx);
            }
        }
        self.shown_editor(window, cx);
        cx.notify();
    }

    fn fill_style(&mut self, fields: model::StyleFields, window: &mut Window, cx: &mut Context<Self>) {
        self.style.aspect_ratio = fields.aspect_ratio;
        self.style.font_family = fields.font_family;
        self.style.font_weight = fields.font_weight;
        self.style.opacity = fields.opacity;
        for (field, text) in [
            (Field::Width, fields.width),
            (Field::Height, fields.height),
            (Field::FontSize, fields.font_size),
            (Field::LineHeight, fields.line_height),
            (Field::TextColor, fields.color),
            (Field::Background, fields.background),
            (Field::BorderColor, fields.border_color),
            (Field::Radius, fields.radius),
            (Field::BorderWidth, fields.border_width),
            (Field::Padding, fields.padding),
            (Field::Margin, fields.margin),
            (Field::Gap, fields.gap),
        ] {
            self.set_field(field, text, window, cx);
        }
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
        self.pointer = Some(point);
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
                let before = self.marks.selected.clone();
                if self.marks.erase_at(point.x, point.y) {
                    self.dropped(&before, cx);
                    if self.marks.selected.is_empty() {
                        self.expanded = false;
                        self.editor_position = None;
                    }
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
        let style_changes = std::mem::take(&mut self.style_changes);
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let shot = encode.await;
            let screenshot = shot.as_ref().map(|(_, width, height)| {
                json!({"dataUrl": "", "width": width, "height": height, "cropRect": crop_rect})
            });
            let annotation = model::payload(&id, (&url, &title), &comment, &marks, &elements, &style_changes, screenshot, &now);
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

    fn render_editor(&self, overlay: (f32, f32), window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bounds = self.marks.bounds()?;
        let theme = cx.theme().clone();
        let frame = self.frame.as_ref()?;
        let scale = f64::from(overlay.0) / frame.css.0;
        let width = EDITOR_WIDTH.min(overlay.0 - 16.);
        let measured = self.editor_bounds.get().size;
        let height = if measured.height > px(0.) { f32::from(measured.height) } else { EDITOR_HEIGHT };
        let to_overlay = |r: Rect| Rect {
            x: r.x * scale,
            y: r.y * scale,
            width: r.width * scale,
            height: r.height * scale,
        };
        let size = (f64::from(width), f64::from(height));
        let viewport = (f64::from(overlay.0), f64::from(overlay.1));
        let (left, top) = match self.editor_position.filter(|_| self.expanded) {
            Some((left, top)) => model::clamp_editor((f64::from(left), f64::from(top)), size, viewport),
            None => model::compact_editor_position(to_overlay(bounds), size, viewport),
        };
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
        let (accent, accent_foreground) = (theme.accent, theme.accent_foreground);
        let adjust_label = if self.expanded { "Collapse annotation editor" } else { "Expand annotation editor" };
        let adjust = div()
            .id("annotation-adjust")
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(theme.muted)
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(move |s| s.bg(accent).text_color(accent_foreground))
            .tooltip(tip(adjust_label))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_expanded(cx)))
            .child(svg().path("app-icons/AnnotationAdjust.svg").size(px(15.)).text_color(theme.muted_foreground));
        let handle = self.expanded.then(|| {
            div()
                .id("annotation-drag")
                .h(px(32.))
                .w(px(24.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .tw(18., 20.)
                .font_weight(FontWeight::BOLD)
                .text_color(theme.muted_foreground)
                .cursor(if self.editor_drag.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
                .tooltip(tip("Drag annotation editor"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let origin = this.editor_bounds.get().origin;
                        this.editor_drag = Some(event.position - origin);
                        cx.notify();
                    }),
                )
                .child("⠿")
        });
        let editor_bounds = self.editor_bounds.clone();
        let measure = canvas(move |b, _, _| editor_bounds.set(b), |_, _, _, _| {})
            .absolute()
            .inset_0();
        let panel = (self.expanded && !self.marks.selected.is_empty())
            .then(|| self.render_style_panel(window, cx));
        Some(
            v_flex()
                .id("annotation-editor")
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .w(px(width))
                .max_h(px(overlay.1 - 16.))
                .overflow_hidden()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border)
                .bg(popup::glass(cx))
                .shadow_2xl()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(measure)
                .child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .p_2()
                        .child(adjust)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .min_h(px(32.))
                                .tw_sm()
                                .py(px(6.))
                                .child(Textarea::new(&self.comment).appearance(false).xsmall().text_size(px(14.)).line_height(px(20.))),
                        )
                        .children(handle)
                        .child(attach),
                )
                .children(panel)
                .capture_action(cx.listener(|this, _: &input::Escape, _, cx| this.cancel(cx)))
                .into_any_element(),
        )
    }

    /// `stylePanel`: Text, Colors, Borders and Sizing, each `createField` a label and a control.
    fn render_style_panel(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mono = theme.mono_font_family.clone();
        let label = |text: &'static str| {
            div()
                .w(px(82.))
                .flex_none()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let row = |text: &'static str, control: AnyElement| {
            h_flex().min_h(px(28.)).gap_2().child(label(text)).child(div().flex_1().min_w_0().child(control))
        };
        let boxed = || {
            div()
                .relative()
                .h(px(28.))
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.input)
                .bg(theme.background)
                .shadow(crate::ui::dialog::control_shadow())
                .font_family(mono.clone())
                .tw_xs()
                .text_color(theme.foreground)
        };
        let field = |field: Field, unit: Option<&'static str>| {
            let input = self.field_input(field);
            let id = SharedString::from(format!("annotation-field-{field:?}"));
            boxed()
                .id(id)
                .px_2()
                .when(unit.is_some(), |d| d.pr(px(30.)))
                .children(input.map(|input| Input::new(&input).appearance(false).px_0().h(px(26.)).w_full().text_size(px(12.)).font_family(mono.clone())))
                .children(unit.map(|unit| {
                    div()
                        .absolute()
                        .right(px(8.))
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(unit)
                }))
                .into_any_element()
        };
        let accent = theme.accent;
        let select = |which: Select, value: &str, options: &'static [&'static str], cx: &mut Context<Self>| {
            let open = self.style.select == Some(which);
            let current = value.to_owned();
            let menu = open.then(|| {
                let view = cx.entity().downgrade();
                let menu = popup::menu(cx)
                    .id(SharedString::from(format!("annotation-select-{which:?}")))
                    .children(options.iter().map(|option| {
                        let option = *option;
                        popup::item(SharedString::from(format!("annotation-option-{which:?}-{option}")), cx)
                            .font_family(mono.clone())
                            .tw_xs()
                            .when(option == current, |d| d.bg(accent))
                            .child(option)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.style.select = None;
                                let property = match which {
                                    Select::Family => {
                                        this.style.font_family = option.into();
                                        "font-family"
                                    }
                                    Select::Weight => {
                                        this.style.font_weight = option.into();
                                        "font-weight"
                                    }
                                };
                                this.set_style(property, option.into(), cx);
                                cx.notify();
                            }))
                    }));
                super::super::dropdown(
                    SharedString::from(format!("annotation-dropdown-{which:?}")),
                    30.,
                    false,
                    menu,
                    move |_, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.style.select = None;
                            cx.notify();
                        });
                    },
                )
            });
            div()
                .relative()
                .child(
                    boxed()
                        .id(SharedString::from(format!("annotation-{which:?}")))
                        .px_2()
                        .cursor_pointer()
                        .child(div().truncate().child(value.to_owned()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.style.select = if this.style.select == Some(which) { None } else { Some(which) };
                            this.style.picker = None;
                            cx.notify();
                        })),
                )
                .children(menu)
                .into_any_element()
        };
        let color = |field: Field, cx: &mut Context<Self>| {
            let Some((_, slot)) = field.color() else {
                return div().into_any_element();
            };
            let swatch = self.style.swatches[slot].clone();
            let fill = gpui_kit::Rgba::try_from(swatch.as_str()).map(Hsla::from).unwrap_or(black());
            let input = self.field_input(field);
            let picker = self
                .style
                .picker
                .filter(|(open, _)| *open == slot)
                .map(|(_, hsv)| self.render_picker(slot, hsv, cx));
            div()
                .relative()
                .child(
                    boxed()
                        .px_1()
                        .gap_1()
                        .child(
                            div()
                                .id(SharedString::from(format!("annotation-swatch-{slot}")))
                                .size(px(20.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.style.select = None;
                                    this.style.picker = match this.style.picker {
                                        Some((open, _)) if open == slot => None,
                                        _ => Some((slot, crate::ui::settings::theme_editor::picker::hex_to_hsv(&this.style.swatches[slot]))),
                                    };
                                    cx.notify();
                                }))
                                .child(div().w(px(16.)).h(px(12.)).border_1().border_color(rgb(0x777777)).bg(fill)),
                        )
                        .children(input.map(|input| Input::new(&input).appearance(false).px_0().h(px(26.)).flex_1().min_w_0().text_size(px(12.)).font_family(mono.clone()))),
                )
                .children(picker)
                .into_any_element()
        };
        let section = |rows: Vec<AnyElement>| {
            v_flex().gap_1().border_t_1().border_color(theme.border).py_2().children(rows)
        };
        let text = section(vec![
            row("Font", select(Select::Family, &self.style.font_family, &model::FONT_FAMILIES, cx)).into_any_element(),
            row("Font size", field(Field::FontSize, Some("px"))).into_any_element(),
            row("Font weight", select(Select::Weight, &self.style.font_weight, &model::FONT_WEIGHTS, cx)).into_any_element(),
            row("Line height", field(Field::LineHeight, None)).into_any_element(),
        ]);
        let colors = section(vec![
            row("Text color", color(Field::TextColor, cx)).into_any_element(),
            row("Background", color(Field::Background, cx)).into_any_element(),
            row("Opacity", self.render_range(cx)).into_any_element(),
        ]);
        let borders = section(vec![
            row("Radius", field(Field::Radius, Some("px"))).into_any_element(),
            row("Border color", color(Field::BorderColor, cx)).into_any_element(),
            row("Border width", field(Field::BorderWidth, Some("px"))).into_any_element(),
        ]);
        let locked = self.style.aspect_locked;
        let lock = div()
            .id("annotation-aspect")
            .absolute()
            .left_0()
            .top(px(10.))
            .w(px(18.))
            .h(px(38.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .bg(if locked { theme.primary.opacity(0.1) } else { theme.muted })
            .tooltip(tip("Lock aspect ratio"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.style.aspect_locked = !this.style.aspect_locked;
                cx.notify();
            }))
            .child(
                svg()
                    .path(if locked { "app-icons/AnnotationAspectLocked.svg" } else { "app-icons/AnnotationAspectUnlocked.svg" })
                    .size(px(14.))
                    .text_color(if locked { theme.primary } else { theme.muted_foreground }),
            );
        let dimensions = h_flex()
            .gap_2()
            .child(
                v_flex()
                    .w(px(82.))
                    .flex_none()
                    .gap_2()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child("Width")
                    .child("Height"),
            )
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .pl(px(22.))
                    .child(field(Field::Width, Some("px")))
                    .child(field(Field::Height, Some("px")))
                    .child(lock),
            );
        let sizing = section(vec![
            dimensions.into_any_element(),
            row("Padding", field(Field::Padding, None)).into_any_element(),
            row("Margin", field(Field::Margin, None)).into_any_element(),
            row("Gap", field(Field::Gap, None)).into_any_element(),
        ]);
        let max = (f32::from(window.viewport_size().height) - 180.).clamp(0., 176.);
        v_flex()
            .id("annotation-style-panel")
            .max_h(px(max))
            .overflow_y_scroll()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.4))
            .px_3()
            .child(text)
            .child(colors)
            .child(borders)
            .child(sizing)
            .into_any_element()
    }

    /// `<input type="range">` for opacity, 0 to 1 in steps of 0.05, in the primary color.
    fn render_range(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let ratio = self.style.opacity.clamp(0., 1.) as f32;
        let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let measured = bounds.clone();
        let set = move |this: &mut Self, position: Point<Pixels>, cx: &mut Context<Self>| {
            let bounds = measured.get();
            let travel = (f32::from(bounds.size.width) - 16.).max(1.);
            let raw = (f32::from(position.x - bounds.origin.x) - 8.) / travel;
            let value = ((f64::from(raw.clamp(0., 1.)) / 0.05).round() * 0.05 * 100.).round() / 100.;
            if (value - this.style.opacity).abs() > f64::EPSILON {
                this.style.opacity = value;
                this.set_style("opacity", js_number(value), cx);
                cx.notify();
            }
        };
        let press = set.clone();
        div()
            .id("annotation-opacity")
            .relative()
            .h(px(16.))
            .w_full()
            .cursor_pointer()
            .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(6.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme.muted_foreground.opacity(0.3))
                    .child(div().h_full().w(relative(ratio)).rounded_full().bg(theme.primary)),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(ratio))
                    .ml(px(-8. * ratio * 2. + 0.))
                    .size(px(16.))
                    .rounded_full()
                    .bg(theme.primary),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                press(this, event.position, cx)
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    set(this, event.position, cx)
                }
            }))
            .into_any_element()
    }

    /// The color input's chooser: the theme editor's saturation plane and hue slider.
    fn render_picker(&self, slot: usize, hsv: crate::ui::settings::theme_editor::picker::Hsv, cx: &mut Context<Self>) -> AnyElement {
        use crate::ui::settings::theme_editor::picker;
        let theme = cx.theme().clone();
        let plane: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let hue: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let (plane_at, hue_at) = (plane.clone(), hue.clone());
        let view = cx.entity().downgrade();
        let menu = popup::menu(cx)
            .id(SharedString::from(format!("annotation-picker-{slot}")))
            .w(px(208.))
            .p_2()
            .gap_2()
            .child(
                div()
                    .id("annotation-picker-plane")
                    .relative()
                    .h(px(128.))
                    .w_full()
                    .rounded(px(6.))
                    .overflow_hidden()
                    .bg(picker::pure_hue(hsv.h))
                    .children(picker::plane_layers())
                    .child(canvas(move |b, _, _| plane.set(b), |_, _, _, _| {}).absolute().inset_0())
                    .child(
                        div()
                            .absolute()
                            .left(relative(hsv.s))
                            .top(relative(1. - hsv.v))
                            .ml(px(-6.))
                            .mt(px(-6.))
                            .size(px(12.))
                            .rounded_full()
                            .border_2()
                            .border_color(white()),
                    )
                    .on_mouse_down(MouseButton::Left, cx.listener({
                        let plane = plane_at.clone();
                        move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let h = this.style.picker.map_or(0., |(_, hsv)| hsv.h);
                            this.pick_color(slot, picker::plane_at(plane.get(), event.position, h), window, cx)
                        }
                    }))
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            let h = this.style.picker.map_or(0., |(_, hsv)| hsv.h);
                            this.pick_color(slot, picker::plane_at(plane_at.get(), event.position, h), window, cx)
                        }
                    })),
            )
            .child(
                div()
                    .id("annotation-picker-hue")
                    .relative()
                    .w_full()
                    .py_1()
                    .child(picker::hue_track())
                    .child(canvas(move |b, _, _| hue.set(b), |_, _, _, _| {}).absolute().inset_0())
                    .on_mouse_down(MouseButton::Left, cx.listener({
                        let hue = hue_at.clone();
                        move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let hsv = this.style.picker.map_or(hsv, |(_, hsv)| hsv);
                            let h = picker::hue_at(hue.get(), event.position);
                            this.pick_color(slot, picker::Hsv { h, ..hsv }, window, cx)
                        }
                    }))
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            let hsv = this.style.picker.map_or(hsv, |(_, hsv)| hsv);
                            let h = picker::hue_at(hue_at.get(), event.position);
                            this.pick_color(slot, picker::Hsv { h, ..hsv }, window, cx)
                        }
                    })),
            )
            .child(
                div()
                    .tw_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(self.style.swatches[slot].clone()),
            );
        super::super::dropdown(
            SharedString::from(format!("annotation-picker-dropdown-{slot}")),
            30.,
            false,
            menu,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.style.picker = None;
                    cx.notify();
                });
            },
        )
    }
}

/// A number as JavaScript writes it.
fn js_number(value: f64) -> String {
    format!("{value}")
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let editor = if ready { self.render_editor(overlay, window, cx) } else { None };
        let editor_drag = self.editor_drag.is_some().then(|| {
            div()
                .id("annotation-editor-drag")
                .absolute()
                .inset_0()
                .occlude()
                .cursor(CursorStyle::ClosedHand)
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    let Some(offset) = this.editor_drag else { return };
                    if event.pressed_button != Some(MouseButton::Left) {
                        this.editor_drag = None;
                        cx.notify();
                        return;
                    }
                    let origin = this.bounds.get().origin;
                    let at = event.position - offset - origin;
                    this.editor_position = Some((f32::from(at.x), f32::from(at.y)));
                    cx.notify();
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.editor_drag = None;
                    cx.notify();
                }))
        });
        div()
            .id("preview-annotation")
            .occlude()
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
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
            .capture_action(cx.listener(|this, _: &input::Escape, _, cx| this.cancel(cx)))
            .child(measure)
            .children(frame)
            .children(marks)
            .children(stroke_layer)
            .when(ready, |d| d.child(self.render_toolbar(cx)))
            .children(editor)
            .children(editor_drag)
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
