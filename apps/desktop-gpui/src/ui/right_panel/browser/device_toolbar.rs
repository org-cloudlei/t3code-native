//! `BrowserDeviceToolbar` over an emulated viewport, with `BrowserViewportResizeHandles` and
//! the drag of `useBrowserViewportResize`.

use crate::i18n::{t_jsx, t_jsx_ctx};
use super::super::{MenuState, dropdown, icon_xs};
use crate::i18n::{t, t_ctx, t_with};
use super::{BrowserStore, TabKey};
use crate::model::browser::viewport::{self as model, Direction, Layout, Size, Viewport};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Width,
    Height,
}

/// A rail press: where it started, at what size, and the size it has reached.
#[derive(Clone, Copy)]
struct Drag {
    direction: Direction,
    start: Point<Pixels>,
    from: Size,
    to: Size,
    /// The viewport's key the drag started on; a newer viewport ends it.
    source: u64,
    /// Arrow keys on a focused rail, committed once they pause.
    keyboard: bool,
}

/// `KEYBOARD_RESIZE_COMMIT_DELAY_MS`.
const KEYBOARD_COMMIT: std::time::Duration = std::time::Duration::from_millis(150);

const RAILS: [Direction; 5] = [
    Direction::West,
    Direction::East,
    Direction::South,
    Direction::SouthWest,
    Direction::SouthEast,
];

pub struct DeviceToolbar {
    store: Entity<BrowserStore>,
    key: TabKey,
    width_input: Entity<InputState>,
    height_input: Entity<InputState>,
    /// The typed size, until it's applied or dropped (`customSize`).
    custom: Option<Axis>,
    editing: bool,
    /// The locked aspect ratio (`aspectRatioLocked`).
    locked: bool,
    pending: bool,
    select: MenuState,
    drag: Option<Drag>,
    shown: String,
    /// The panel's width, which the toolbar spans (`width` in the web).
    toolbar_width: f32,
    /// The rails, which take arrow keys while focused.
    rail_focus: [FocusHandle; 5],
    /// Counts key presses, so only the last one's pause commits.
    key_presses: u64,
    _subscriptions: Vec<Subscription>,
}

fn key_hash(viewport: &Viewport) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    viewport.key().hash(&mut hasher);
    hasher.finish()
}

fn number(value: f64) -> String {
    format!("{}", value.round() as i64)
}

impl DeviceToolbar {
    pub fn new(store: Entity<BrowserStore>, key: TabKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let width_input = cx.new(|cx| InputState::new(window, cx));
        let height_input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&width_input, window, |this, _, event: &InputEvent, window, cx| {
                this.input_event(Axis::Width, event, window, cx)
            }),
            cx.subscribe_in(&height_input, window, |this, _, event: &InputEvent, window, cx| {
                this.input_event(Axis::Height, event, window, cx)
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
        ];
        Self {
            store,
            key,
            width_input,
            height_input,
            custom: None,
            editing: false,
            locked: false,
            pending: false,
            select: MenuState::default(),
            drag: None,
            shown: String::new(),
            toolbar_width: 0.,
            rail_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            key_presses: 0,
            _subscriptions: subscriptions,
        }
    }

    fn stored(&self, cx: &App) -> Viewport {
        self.store.read(cx).viewport(&self.key)
    }

    /// The viewport the page lays out at and the toolbar shows: a drag's size while one is held.
    pub fn effective(&self, cx: &App) -> Viewport {
        let setting = self.stored(cx);
        match self.drag {
            Some(drag) if drag.source == key_hash(&setting) => Viewport::freeform(drag.to),
            _ => setting,
        }
    }

    fn setting(&self, cx: &App) -> Viewport {
        self.effective(cx)
    }

    fn ratio(&self, cx: &App) -> Option<f64> {
        let size = self.setting(cx).size()?;
        self.locked.then(|| size.width / size.height)
    }

    fn typed(&self, cx: &App) -> (String, String) {
        (
            self.width_input.read(cx).value().to_string(),
            self.height_input.read(cx).value().to_string(),
        )
    }

    /// The typed size as the lock reads it, when it is valid.
    fn custom_size(&self, cx: &App) -> Option<Size> {
        let (width, height) = self.typed(cx);
        let current = self.setting(cx).size()?;
        let locked = self.ratio(cx).and(self.custom).map(|axis| {
            (current, if axis == Axis::Height { "height" } else { "width" })
        });
        model::custom_size_valid(&width, &height, locked)
    }

    fn input_event(&mut self, axis: Axis, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Focus => self.editing = true,
            InputEvent::Change => {
                if !self.editing {
                    return;
                }
                self.custom = Some(axis);
                // A locked ratio follows the typed side into the other field.
                if let (Some(ratio), Some(current)) = (self.ratio(cx), self.setting(cx).size()) {
                    let (width, height) = self.typed(cx);
                    let typed = if axis == Axis::Width { &width } else { &height };
                    if let Ok(value) = typed.trim().parse::<f64>()
                        && value.fract() == 0.
                        && (model::MIN_DIMENSION..=model::MAX_DIMENSION).contains(&value)
                    {
                        let resized = model::resize_freeform(
                            current,
                            if axis == Axis::Width { (value - current.width, 0.) } else { (0., value - current.height) },
                            1.,
                            if axis == Axis::Width { Direction::East } else { Direction::South },
                            Some(ratio),
                        );
                        let (other, text) = if axis == Axis::Width {
                            (&self.height_input, number(resized.height))
                        } else {
                            (&self.width_input, number(resized.width))
                        };
                        if other.read(cx).value().as_ref() != text {
                            other.update(cx, |input, cx| input.set_value(text, window, cx));
                        }
                    }
                }
            }
            InputEvent::PressEnter { .. } => self.apply_custom(window, cx),
            InputEvent::Blur => {
                let focused = self.width_input.focus_handle(cx).is_focused(window)
                    || self.height_input.focus_handle(cx).is_focused(window);
                if !focused {
                    self.apply_custom(window, cx);
                }
            }
        }
        cx.notify();
    }

    /// `applyCustomSize`.
    fn apply_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.custom_size(cx);
        let current = self.setting(cx).size();
        self.editing = false;
        self.custom = None;
        match (size, current) {
            (Some(size), Some(current)) if size != current => {
                self.apply(Viewport::freeform(size), self.locked, cx)
            }
            _ => self.show_setting(window, cx),
        }
    }

    fn show_setting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.setting(cx).size() else {
            return;
        };
        for (input, value) in [(&self.width_input, current.width), (&self.height_input, current.height)] {
            let text = number(value);
            if input.read(cx).value().as_ref() != text {
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
    }

    /// `commitViewportAndAspectRatio`.
    fn apply(&mut self, viewport: Viewport, locked: bool, cx: &mut Context<Self>) {
        self.pending = true;
        let key = self.key.clone();
        let task = self.store.update(cx, |store, cx| store.resize_viewport(&key, viewport, cx));
        cx.spawn(async move |this, cx| {
            let ok = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                if ok {
                    this.locked = locked;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select_preset(&mut self, preset: Option<&'static model::Preset>, cx: &mut Context<Self>) {
        self.select.dismiss();
        let setting = self.setting(cx);
        let Some(current) = setting.size() else { return };
        match preset {
            None if matches!(setting, Viewport::Freeform { .. }) => {}
            None => self.apply(Viewport::freeform(current), self.locked, cx),
            Some(preset) => {
                if let Some(viewport) = model::preset_viewport(preset.id) {
                    self.apply(viewport, self.locked, cx);
                }
            }
        }
        cx.notify();
    }

    fn rotate(&mut self, cx: &mut Context<Self>) {
        let setting = self.setting(cx);
        let Some(current) = setting.size() else { return };
        let source = self
            .custom_size(cx)
            .filter(|typed| *typed != current)
            .map(Viewport::freeform)
            .unwrap_or(setting);
        let rotated = match source {
            Viewport::Preset { width, height, preset_id } => Viewport::Preset {
                width: height,
                height: width,
                preset_id,
            },
            Viewport::Freeform { width, height } => Viewport::Freeform {
                width: height,
                height: width,
            },
            Viewport::Fill => return,
        };
        self.custom = None;
        self.editing = false;
        self.apply(rotated, self.locked, cx);
    }

    /// A rail press (`handleResizePointerDown`).
    pub fn begin_drag(&mut self, direction: Direction, position: Point<Pixels>, cx: &mut Context<Self>) {
        let setting = self.effective(cx);
        let Some(from) = setting.size() else { return };
        self.drag = Some(Drag {
            direction,
            start: position,
            from,
            to: from,
            source: key_hash(&self.stored(cx)),
            keyboard: false,
        });
        cx.notify();
    }

    /// `handleResizeKeyDown`: 10px per arrow (50 with Shift) at the tab's zoom, shown at once and
    /// committed when the keys pause.
    fn resize_key(&mut self, direction: Direction, event: &KeyDownEvent, zoom: f64, cx: &mut Context<Self>) -> bool {
        let Some(current) = self.effective(cx).size() else { return false };
        let Some(stored) = self.stored(cx).size() else { return false };
        let step = if event.keystroke.modifiers.shift { 50. } else { 10. } * zoom;
        let width = direction.east() || direction.west();
        let height = direction.north() || direction.south();
        let delta = match event.keystroke.key.as_str() {
            "left" if width => (-step, 0.),
            "right" if width => (step, 0.),
            "up" if height => (0., -step),
            "down" if height => (0., step),
            _ => return false,
        };
        let source = key_hash(&self.stored(cx));
        let base = self
            .drag
            .filter(|drag| drag.keyboard && drag.source == source)
            .map_or(current, |drag| drag.to);
        let next = model::resize_freeform(base, delta, zoom, direction, self.ratio(cx));
        if next == base {
            return true;
        }
        self.drag = Some(Drag {
            direction,
            start: point(px(0.), px(0.)),
            from: stored,
            to: next,
            source,
            keyboard: true,
        });
        self.key_presses += 1;
        let press = self.key_presses;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(KEYBOARD_COMMIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.key_presses == press && this.drag.is_some_and(|drag| drag.keyboard) {
                    this.end_drag(cx);
                }
            });
        })
        .detach();
        cx.notify();
        true
    }

    fn move_drag(&mut self, position: Point<Pixels>, available: Size, zoom: f64, cx: &mut Context<Self>) {
        let ratio = self.ratio(cx);
        let Some(drag) = &mut self.drag else { return };
        let delta = (
            f64::from(f32::from(position.x - drag.start.x)),
            f64::from(f32::from(position.y - drag.start.y)),
        );
        let to = model::resize_from_rail(drag.from, delta, available, zoom, drag.direction, ratio);
        if to != drag.to {
            drag.to = to;
            cx.notify();
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        if drag.to != drag.from && drag.source == key_hash(&self.stored(cx)) {
            let key = self.key.clone();
            let task = self
                .store
                .update(cx, |store, cx| store.resize_viewport(&key, Viewport::freeform(drag.to), cx));
            task.detach();
        }
        cx.notify();
    }

    /// The rails around the page and, while one is held, the size badge and the press layer
    /// that follows the pointer anywhere in the window.
    pub fn render_rails(&self, layout: &Layout, container: Size, zoom: f64, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let focus = |direction: Direction| {
            let index = RAILS.iter().position(|d| *d == direction).unwrap_or(0);
            self.rail_focus[index].clone()
        };
        let focused_fill = theme_fill(cx);
        let theme = cx.theme().clone();
        let rail = model::RAIL as f32;
        let (left, top) = (layout.x as f32, layout.y as f32);
        let (width, height) = (layout.width as f32, layout.height as f32);
        let (right, bottom) = (left + width, top + height);
        let active = self.drag.map(|d| d.direction);
        let grip_color = |direction| {
            if active == Some(direction) {
                theme.foreground
            } else {
                theme.muted_foreground.opacity(0.55)
            }
        };
        let hover = theme.foreground.opacity(0.85);
        let handle = |id: &'static str,
                      direction: Direction,
                      label: &'static str,
                      bounds: (f32, f32, f32, f32),
                      cursor: CursorStyle,
                      grip: AnyElement,
                      cx: &mut Context<Self>| {
            let focus = focus(direction);
            div()
                .id(id)
                .track_focus(&focus)
                .absolute()
                .left(px(bounds.0))
                .top(px(bounds.1))
                .w(px(bounds.2))
                .h(px(bounds.3))
                .flex()
                .items_center()
                .justify_center()
                .cursor(cursor)
                .text_color(grip_color(direction))
                .hover(move |s| s.text_color(hover))
                .focus_visible(move |s| s.bg(focused_fill))
                .tooltip(tip(t_with("{label}. Use arrow keys to resize.", &[("label", &t(label))])))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        // Pressed, the rail keeps the keyboard for its arrow keys.
                        window.focus(&focus, cx);
                        this.begin_drag(direction, event.position, cx)
                    }),
                )
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if this.resize_key(direction, event, zoom, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(grip)
                .into_any_element()
        };
        let vgrip = |color: Hsla| {
            h_flex()
                .gap(px(1.))
                .child(div().w(px(1.)).h(px(24.)).rounded_full().bg(color))
                .child(div().w(px(1.)).h(px(24.)).rounded_full().bg(color))
                .into_any_element()
        };
        let hgrip = |color: Hsla| {
            gpui_kit::component::v_flex()
                .gap(px(1.))
                .child(div().w(px(24.)).h(px(1.)).rounded_full().bg(color))
                .child(div().w(px(24.)).h(px(1.)).rounded_full().bg(color))
                .into_any_element()
        };
        let corner = |mirror: bool, color: Hsla| {
            svg()
                .path(if mirror {
                    "app-icons/ResizeCornerMirrored.svg"
                } else {
                    "app-icons/ResizeCorner.svg"
                })
                .size(px(12.))
                .text_color(color)
                .into_any_element()
        };
        let mut rails = vec![
            handle("viewport-west", Direction::West, "Resize browser viewport from left edge",
                (left - rail, top, rail, height), CursorStyle::ResizeLeftRight, vgrip(grip_color(Direction::West)), cx),
            handle("viewport-east", Direction::East, "Resize browser viewport from right edge",
                (right, top, rail, height), CursorStyle::ResizeLeftRight, vgrip(grip_color(Direction::East)), cx),
            handle("viewport-south", Direction::South, "Resize browser viewport from bottom edge",
                (left, bottom, width, rail), CursorStyle::ResizeUpDown, hgrip(grip_color(Direction::South)), cx),
            handle("viewport-southwest", Direction::SouthWest, "Resize browser viewport from bottom-left corner",
                (left - rail, bottom, rail, rail), CursorStyle::ResizeUpRightDownLeft, corner(true, grip_color(Direction::SouthWest)), cx),
            handle("viewport-southeast", Direction::SouthEast, "Resize browser viewport from bottom-right corner",
                (right, bottom, rail, rail), CursorStyle::ResizeUpLeftDownRight, corner(false, grip_color(Direction::SouthEast)), cx),
        ];
        if let Some(drag) = self.drag {
            rails.push(
                div()
                    .absolute()
                    .left(px(left + width / 2.))
                    .top(px(top + 10.))
                    .child(
                        div()
                            .relative()
                            .left(relative(-0.5))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.border.opacity(0.8))
                            .bg(theme.background.opacity(0.95))
                            .px_2()
                            .py_1()
                            .tw_2xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .shadow_md()
                            .child(format!("{} × {}", number(drag.to.width), number(drag.to.height))),
                    )
                    .into_any_element(),
            );
            let available = model::device_area(container);
            let fit = zoom * layout.scale;
            if drag.keyboard {
                return rails;
            }
            rails.push(
                div()
                    .id("viewport-drag-layer")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .cursor(match drag.direction {
                        Direction::East | Direction::West => CursorStyle::ResizeLeftRight,
                        Direction::South | Direction::North => CursorStyle::ResizeUpDown,
                        Direction::SouthWest | Direction::NorthEast => CursorStyle::ResizeUpRightDownLeft,
                        _ => CursorStyle::ResizeUpLeftDownRight,
                    })
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button != Some(MouseButton::Left) {
                            this.end_drag(cx);
                            return;
                        }
                        this.move_drag(event.position, available, fit, cx)
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
                    .into_any_element(),
            );
        }
        rails
    }

    fn render_select(&self, wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let setting = self.setting(cx);
        let selected = model::selected_preset(&setting);
        let label = selected.map_or_else(
            || t_ctx("Responsive", "browser viewport preset that follows the panel size"),
            |p| p.label.to_owned(),
        );
        let open = self.select.open;
        let hover = theme.accent;
        let trigger = h_flex()
            .id("device-preset")
            .flex_none()
            .w(px(if wide { 144. } else { 96. }))
            .h(px(24.))
            .px_2()
            .gap_1()
            .justify_between()
            .rounded(px(8.))
            .tw_xs()
            .cursor_pointer()
            .when(open, |d| d.bg(hover))
            .hover(move |s| s.bg(hover))
            .when(self.pending, |d| d.opacity(0.64))
            .child(div().min_w_0().truncate().child(label))
            .child(lucide(Lucide::ChevronsUpDown).size(px(14.)).text_color(theme.muted_foreground.opacity(0.8)))
            .when(!self.pending, |d| {
                d.on_click(cx.listener(|this, _, _, cx| {
                    this.select.toggle();
                    cx.notify();
                }))
            });
        let menu = open.then(|| {
            let check = |on: bool, cx: &App| {
                div().size(px(16.)).flex_none().when(on, |d| {
                    d.child(lucide(Lucide::Check).size(px(14.)).text_color(cx.theme().foreground))
                })
            };
            let mut menu = popup::menu(cx)
                .id("device-preset-menu")
                .max_h(px(360.))
                .overflow_y_scroll()
                .child(
                    popup::item("preset-responsive", cx)
                        .child(check(selected.is_none(), cx))
                        .child(t_ctx("Responsive", "browser viewport preset that follows the panel size"))
                        .on_click(cx.listener(|this, _, _, cx| this.select_preset(None, cx))),
                )
                .child(popup::label(t_jsx_ctx("Standard", "group of standard device sizes"), cx));
            for preset in model::PRESETS {
                menu = menu.child(
                    popup::item(SharedString::from(format!("preset-{}", preset.id)), cx)
                        .child(check(selected.is_some_and(|s| s.id == preset.id), cx))
                        .child(
                            h_flex()
                                .flex_1()
                                .justify_between()
                                .gap(px(20.))
                                .child(preset.label)
                                .child(div().tw_xs().text_color(theme.muted_foreground).child(preset.detail)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.select_preset(Some(preset), cx))),
                );
            }
            let view = cx.entity().downgrade();
            dropdown("device-preset-dropdown", 28., false, menu, move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.select.dismiss();
                    cx.notify();
                });
            })
        });
        div().relative().flex_none().child(trigger).children(menu).into_any_element()
    }
}

impl Render for DeviceToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let setting = self.setting(cx);
        // The fields show the setting unless they're being typed in.
        let shown = setting.key();
        if !self.editing && (self.shown != shown || self.custom.is_none()) {
            self.shown = shown;
            self.show_setting(window, cx);
        }
        let valid = self.custom_size(cx).is_some();
        let locked = self.locked;
        let pending = self.pending;
        let danger = theme.danger;
        let field = |input: &Entity<InputState>, narrow: bool, cx: &App| {
            crate::ui::settings::providers::models::compact_input(input, true, cx)
                .flex_none()
                .w(px(if narrow { 52. } else { 56. }))
                .when(!valid, |d| d.border_color(danger.opacity(0.36)))
                .when(pending, |d| d.opacity(0.64))
        };
        let toolbar_width = self.toolbar_width;
        let lock = icon_xs(
            "viewport-lock",
            if locked { Lucide::Link2 } else { Lucide::Unlink2 },
            false,
            locked,
            cx,
        )
        .when(locked, |d| d.text_color(theme.foreground))
        .tooltip(tip(t_jsx(if locked { "Unlock aspect ratio" } else { "Lock aspect ratio" })))
        .when(pending || !valid, |d| d.opacity(0.64).cursor_default())
        .when(!pending && valid, |d| {
            d.on_click(cx.listener(|this, _, _, cx| {
                this.locked = !this.locked;
                cx.notify();
            }))
        });
        let rotate = div()
            .id("viewport-rotate")
            .size(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .text_color(crate::theme::extra(cx).icon_muted)
            .hover({
                let accent = theme.accent;
                move |d| d.bg(accent)
            })
            .tooltip(tip(t("Rotate viewport")))
            .child(svg().path("app-icons/ScreenRotation.svg").size(px(14.)).text_color(crate::theme::extra(cx).icon_muted))
            .when(pending, |d| d.opacity(0.64).cursor_default())
            .when(!pending, |d| d.on_click(cx.listener(|this, _, _, cx| this.rotate(cx))));
        let close = icon_xs("viewport-close", Lucide::X, false, false, cx)
            .tooltip(tip(t("Close device toolbar")))
            .when(!pending, |d| {
                d.on_click(cx.listener(|this, _, _, cx| {
                    this.locked = false;
                    this.apply(Viewport::Fill, false, cx)
                }))
            });
        h_flex()
            .id("device-toolbar")
            .absolute()
            .top_0()
            .left_0()
            .w(px(toolbar_width))
            .h(px(model::TOOLBAR_HEIGHT as f32))
            .px(px(6.))
            .gap(px(2.))
            .border_b_1()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.background.opacity(0.95))
            .overflow_hidden()
            .when(toolbar_width >= 560., |d| {
                d.child(
                    div()
                        .mr(px(2.))
                        .flex_none()
                        .tw_2xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Dimensions")),
                )
            })
            .child(self.render_select(toolbar_width >= 440., cx))
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(field(&self.width_input, toolbar_width < 360., cx))
                    .child(div().tw_xs().text_color(theme.muted_foreground).child("×"))
                    .child(field(&self.height_input, toolbar_width < 360., cx)),
            )
            .child(lock)
            .child(rotate)
            .child(div().flex_1())
            .child(close)
    }
}

/// `focus-visible:bg-foreground/[0.04]`.
fn theme_fill(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(0.04)
}

impl DeviceToolbar {
    pub fn set_width(&mut self, width: f32) {
        self.toolbar_width = width;
    }
}
