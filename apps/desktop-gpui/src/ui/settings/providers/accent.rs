//! `ProviderAccentColorPicker.tsx` at `layout="inline"`: a swatch button opening a
//! saturation/value plane, a hue slider and a hex field (`ui/color-picker.tsx`). Drags preview
//! and commit once on release, so a drag writes settings once.

use super::drivers::normalize_accent;
use super::layout;
use crate::ui::dialog::Variant;
use crate::ui::popup;
use crate::ui::widgets::{lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const FALLBACK: &str = "#2563eb";

pub type Commit = Rc<dyn Fn(String, &mut App)>;

/// The open picker: its color as HSV, a drag that has not been committed, and the draft that
/// shows a just-committed color until the saved value catches up.
#[derive(Default)]
pub struct AccentState {
    picker: Rc<RefCell<Picker>>,
    hex: Option<(Entity<InputState>, Subscription)>,
}

#[derive(Default)]
struct Picker {
    key: String,
    hsv: (f32, f32, f32),
    /// The value the picker was synced against.
    synced: String,
    /// The latest dragged color while a pointer drag runs.
    drag: Option<String>,
    dragging: Option<Target>,
    /// (color, base value, previewing): shown while the saved value is still `base`.
    draft: Option<(String, String, bool)>,
    commit: Option<Commit>,
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Plane,
    Hue,
}

pub fn hex_to_hsv(hex: &str) -> (f32, f32, f32) {
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0) as f32 / 255.;
    if hex.len() != 7 {
        return (0., 0., 0.);
    }
    let (r, g, b) = (channel(1), channel(3), channel(5));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta == 0. {
        0.
    } else if max == r {
        60. * (((g - b) / delta).rem_euclid(6.))
    } else if max == g {
        60. * ((b - r) / delta + 2.)
    } else {
        60. * ((r - g) / delta + 4.)
    };
    let s = if max == 0. { 0. } else { delta / max };
    (h, s, max)
}

pub fn hsv_to_hex(h: f32, s: f32, v: f32) -> String {
    let c = v * s;
    let x = c * (1. - ((h / 60.).rem_euclid(2.) - 1.).abs());
    let m = v - c;
    let (r, g, b) = match (h.rem_euclid(360.) / 60.) as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let byte = |value: f32| ((value + m) * 255.).round().clamp(0., 255.) as u8;
    format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
}

fn hsla_of(hex: &str) -> Hsla {
    let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    rgb(value).into()
}

impl Picker {
    fn color(&self) -> String {
        hsv_to_hex(self.hsv.0, self.hsv.1, self.hsv.2)
    }

    /// `changeHsv`: keyboard steps commit at once; a drag only previews.
    fn change(&mut self, hsv: (f32, f32, f32), cx: &mut App) {
        self.hsv = hsv;
        let color = self.color();
        if self.dragging.is_some() {
            self.drag = Some(color.clone());
            self.draft = Some((color, self.synced.clone(), true));
        } else {
            self.commit_color(color, cx);
        }
    }

    fn commit_color(&mut self, color: String, cx: &mut App) {
        let normalized = normalize_accent(Some(&color)).unwrap_or_default();
        self.draft = Some((normalized.clone(), self.synced.clone(), false));
        if let Some(commit) = self.commit.clone() {
            commit(normalized, cx);
        }
    }
}

/// The inline picker for the instance `key`, showing `value` (a saved `#rrggbb`, or empty).
pub fn accent_picker(
    state: &mut AccentState,
    key: &str,
    display_name: &str,
    value: &str,
    on_commit: Commit,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    {
        let mut picker = state.picker.borrow_mut();
        if picker.key != key {
            *picker = Picker {
                key: key.to_owned(),
                ..Default::default()
            };
        }
        picker.commit = Some(on_commit);
        if picker.draft.as_ref().is_some_and(|(_, base, _)| base != value) {
            picker.draft = None;
        }
        let shown = picker
            .draft
            .as_ref()
            .map(|(color, ..)| color.clone())
            .unwrap_or_else(|| value.to_owned());
        let normalized = normalize_accent(Some(&shown)).unwrap_or_else(|| FALLBACK.into());
        if picker.synced != value || picker.key.is_empty() {
            if picker.color() != normalized.to_lowercase() {
                picker.hsv = hex_to_hsv(&normalized);
            }
            picker.synced = value.to_owned();
        }
        if picker.hsv == (0., 0., 0.) && picker.dragging.is_none() && picker.draft.is_none() {
            picker.hsv = hex_to_hsv(&normalized);
        }
    }
    let picker = state.picker.clone();
    let shown = {
        let p = picker.borrow();
        p.draft
            .as_ref()
            .map(|(color, ..)| color.clone())
            .unwrap_or_else(|| value.to_owned())
    };
    let normalized = normalize_accent(Some(&shown));
    let hex = state
        .hex
        .get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx));
            let picker = picker.clone();
            let subscription = window.subscribe(&input, cx, move |input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    let next = input.read(cx).value().to_string();
                    if normalize_accent(Some(&next)).is_some() && next.len() == 7 {
                        let mut p = picker.borrow_mut();
                        p.hsv = hex_to_hsv(&next.to_lowercase());
                        p.commit_color(next, cx);
                    }
                }
            });
            (input, subscription)
        })
        .0
        .clone();
    if !hex.read(cx).focus_handle(cx).is_focused(window) {
        let color = picker.borrow().color();
        if hex.read(cx).value().as_ref() != color {
            hex.update(cx, |s, cx| s.set_value(color, window, cx));
        }
    }
    let accent = theme.accent;
    let trigger = div()
        .id(SharedString::from(format!("{key}-accent")))
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .text_color(theme.muted_foreground)
        .relative()
        .map(|d| match &normalized {
            // An inline color in the web, so it stays over the pressed state's fill.
            Some(color) => d.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.))
                    .bg(hsla_of(color)),
            ),
            None => d
                .hover(move |s| s.bg(accent))
                .child(lucide(Lucide::Plus).size(px(16.))),
        })
        .tooltip(tip(if normalized.is_some() {
            crate::i18n::t_with("Change accent color for {provider}", &[("provider", display_name)])
        } else {
            crate::i18n::t_with("Add accent color for {provider}", &[("provider", display_name)])
        }));
    let has_color = normalized.is_some();
    let close_picker = picker.clone();
    Popover::new(SharedString::from(format!("{key}-accent-popover")))
        .anchor(Anchor::TopLeft)
        .appearance(false)
        .on_open_change(move |open, _, cx| {
            if !*open {
                let mut p = close_picker.borrow_mut();
                if let Some((color, base, true)) = p.draft.clone()
                    && base == p.synced
                {
                    p.commit_color(color, cx);
                }
            }
        })
        .trigger(popup::trigger(trigger))
        .content(move |_, window, cx| {
            let popover = cx.entity();
            let theme = cx.theme().clone();
            let border = theme.border.opacity(0.6);
            let (add_picker, clear_picker) = (picker.clone(), picker.clone());
            let (add_popover, clear_popover) = (popover.clone(), popover.clone());
            popup::surface(cx)
                .mt(px(6.))
                .overflow_hidden()
                .child(
                    v_flex()
                        .w(px(224.))
                        .bg(theme.popover)
                        .child(plane(picker.clone(), window, cx))
                        .child(
                            v_flex()
                                .gap_3()
                                .p_3()
                                .child(hue(picker.clone(), cx))
                                .child(hex_field(&hex, cx))
                                .when(!has_color, |d| {
                                    d.child(
                                        layout::compact_button(
                                            "accent-add",
                                            None,
                                            crate::i18n::t_jsx("Add color"),
                                            Variant::Primary,
                                            true,
                                            cx,
                                        )
                                        .w_full()
                                        .on_click(move |_, window, cx| {
                                            let color = add_picker.borrow().color();
                                            add_picker.borrow_mut().commit_color(color, cx);
                                            add_popover.update(cx, |s, cx| s.dismiss(window, cx));
                                        }),
                                    )
                                }),
                        ),
                )
                .when(has_color, |d| {
                    d.child(
                        div().border_t_1().border_color(border).p_1().child(
                            layout::compact_button(
                                "accent-clear",
                                Some(Lucide::X),
                                crate::i18n::t_jsx("Clear color"),
                                Variant::GhostMuted,
                                true,
                                cx,
                            )
                            .w_full()
                            .justify_start()
                            .on_click(move |_, window, cx| {
                                clear_picker.borrow_mut().commit_color(String::new(), cx);
                                clear_popover.update(cx, |s, cx| s.dismiss(window, cx));
                            }),
                        ),
                    )
                })
        })
        .into_any_element()
}

fn hex_field(input: &Entity<InputState>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let frame = div()
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.input)
        .bg(layout::control_bg(cx));
    crate::ui::widgets::input_focus_ring(frame, &input.read(cx).focus_handle(cx), cx)
        .child(
            Input::new(input)
                .appearance(false)
                .h(px(26.))
                .px(px(7.))
                .py_0()
                .font_family(theme.mono_font_family.clone())
                .text_size(px(12.)),
        )
        .into_any_element()
}

fn thumb(size: f32) -> Div {
    div()
        .absolute()
        .size(px(size))
        .rounded_full()
        .border_2()
        .border_color(white())
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.4),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        }])
}

/// The saturation/value plane (`variant="edge"`: full width, 144px, square corners).
fn plane(picker: Rc<RefCell<Picker>>, _: &mut Window, _: &App) -> AnyElement {
    let (h, s, v) = picker.borrow().hsv;
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::new(Cell::new(Bounds::default()));
    let base: Hsla = hsla_of(&hsv_to_hex(h, 1., 1.));
    let paint_bounds = bounds.clone();
    let events = picker.clone();
    div()
        .relative()
        .w_full()
        .h(px(144.))
        .cursor(CursorStyle::Crosshair)
        .child(
            canvas(
                move |b, _, _| paint_bounds.set(b),
                move |b, _, window, _| {
                    window.paint_quad(fill(b, base));
                    window.paint_quad(fill(
                        b,
                        linear_gradient(
                            90.,
                            linear_color_stop(white(), 0.),
                            linear_color_stop(white().opacity(0.), 1.),
                        ),
                    ));
                    window.paint_quad(fill(
                        b,
                        linear_gradient(
                            0.,
                            linear_color_stop(black(), 0.),
                            linear_color_stop(black().opacity(0.), 1.),
                        ),
                    ));
                    drag_listeners(events.clone(), Target::Plane, b, window);
                },
            )
            .absolute()
            .inset_0(),
        )
        .child(
            thumb(12.)
                .left(relative(s))
                .top(relative(1. - v))
                .ml(px(-6.))
                .mt(px(-6.)),
        )
        .into_any_element()
}

/// The hue slider: a 10px rainbow track in a 24px row with a 16px thumb.
fn hue(picker: Rc<RefCell<Picker>>, _: &App) -> AnyElement {
    let h = picker.borrow().hsv.0;
    let stops = [
        0xff0000u32, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xff0000,
    ];
    let events = picker.clone();
    div()
        .relative()
        .w_full()
        .h(px(24.))
        .flex()
        .items_center()
        .cursor_pointer()
        .child(
            div()
                .w_full()
                .h(px(10.))
                .rounded_full()
                .overflow_hidden()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, _| {
                            let segment = b.size.width / 6.;
                            for (index, pair) in stops.windows(2).enumerate() {
                                let from: Hsla = rgb(pair[0]).into();
                                let to: Hsla = rgb(pair[1]).into();
                                let origin = point(b.origin.x + segment * index as f32, b.origin.y);
                                window.paint_quad(fill(
                                    Bounds::new(origin, size(segment + px(0.5), b.size.height)),
                                    linear_gradient(
                                        90.,
                                        linear_color_stop(from, 0.),
                                        linear_color_stop(to, 1.),
                                    ),
                                ));
                            }
                        },
                    )
                    .size_full(),
                ),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |b, _, window, _| drag_listeners(events.clone(), Target::Hue, b, window),
            )
            .absolute()
            .inset_0(),
        )
        .child(thumb(16.).left(relative(h / 360.)).ml(px(-8.)))
        .into_any_element()
}

/// Pointer down on `bounds` starts a drag; moves anywhere preview, release commits once.
fn drag_listeners(picker: Rc<RefCell<Picker>>, target: Target, bounds: Bounds<Pixels>, window: &mut Window) {
    let apply = move |picker: &Rc<RefCell<Picker>>, position: Point<Pixels>, cx: &mut App| {
        let x = ((position.x - bounds.origin.x) / bounds.size.width).clamp(0., 1.);
        let y = ((position.y - bounds.origin.y) / bounds.size.height).clamp(0., 1.);
        let mut p = picker.borrow_mut();
        let (h, s, v) = p.hsv;
        let next = match target {
            Target::Plane => (h, x, 1. - y),
            Target::Hue => (x * 360., s, v),
        };
        p.change(next, cx);
    };
    let down = picker.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && bounds.contains(&event.position)
        {
            down.borrow_mut().dragging = Some(target);
            apply(&down, event.position, cx);
            window.refresh();
        }
    });
    let moving = picker.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.pressed_button == Some(MouseButton::Left)
            && moving.borrow().dragging == Some(target)
        {
            apply(&moving, event.position, cx);
            window.refresh();
        }
    });
    let up = picker;
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && up.borrow().dragging == Some(target)
        {
            let mut p = up.borrow_mut();
            p.dragging = None;
            if let Some(color) = p.drag.take() {
                p.commit_color(color, cx);
            }
            window.refresh();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{hex_to_hsv, hsv_to_hex};

    #[test]
    fn colors_round_trip_through_hsv() {
        for hex in ["#2563eb", "#ff0000", "#00ff00", "#123456", "#ffffff", "#000000"] {
            let (h, s, v) = hex_to_hsv(hex);
            assert_eq!(hsv_to_hex(h, s, v), hex);
        }
    }
}
