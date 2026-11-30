//! `.settings-slider` (`index.css`) with its `<output>` pill, as Appearance's rows draw them:
//! a 6px track filled with `--primary` to a 16px ringed thumb.

use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// Every slider listens for slider drags, so each drag names the one it started on.
#[derive(Clone)]
struct SliderDrag(SharedString);

struct Empty;

impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

impl Range {
    fn snap(&self, ratio: f32) -> f32 {
        let raw = self.min + ratio.clamp(0., 1.) * (self.max - self.min);
        let steps = ((raw - self.min) / self.step).round();
        (self.min + steps * self.step).clamp(self.min, self.max)
    }
}

/// The value pill (`min-w-12 rounded-md bg-muted px-2 py-1 font-mono text-xs`).
pub fn output(text: impl Into<SharedString>, min_width: f32, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .min_w(px(min_width))
        .flex_none()
        .rounded(px(6.))
        .bg(theme.muted)
        .px_2()
        .py_1()
        .text_center()
        .font_family(theme.mono_font_family.clone())
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .child(text.into())
}

/// The range input: clicking or dragging anywhere on it sets the value, snapped to `step`.
pub fn slider(
    id: impl Into<SharedString>,
    value: f32,
    range: Range,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let ratio = ((value - range.min) / (range.max - range.min)).clamp(0., 1.);
    let primary = theme.primary;
    let rest = theme.muted_foreground.opacity(0.22);
    let edge = theme.border.opacity(0.55);
    let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
    let range = Rc::new(range);
    let on_change = Rc::new(on_change);
    let set = {
        let (bounds, range, on_change) = (bounds.clone(), range.clone(), on_change.clone());
        move |position: Point<Pixels>, known: Option<Bounds<Pixels>>, window: &mut Window, cx: &mut App| {
            let Some(bounds) = known.or(bounds.get()) else {
                return;
            };
            // The thumb's center travels from 8px in to 8px from the end.
            let travel = f32::from(bounds.size.width) - 16.;
            let ratio = (f32::from(position.x - bounds.origin.x) - 8.) / travel.max(1.);
            on_change(range.snap(ratio), window, cx);
        }
    };
    let set = Rc::new(set);
    let (down, moved) = (set.clone(), set);
    let recorder = bounds.clone();
    let id: SharedString = id.into();
    let drag_id = id.clone();
    div()
        .id(id.clone())
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(24.))
        .cursor_pointer()
        .child(
            canvas(move |b, _, _| recorder.set(Some(b)), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(9.))
                .h(px(6.))
                .rounded_full()
                .overflow_hidden()
                .bg(rest)
                .shadow(vec![BoxShadow {
                    color: edge,
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: true,
                }])
                .child(
                    // Filled to the thumb's center: `progress + (0.5 - ratio)rem`.
                    h_flex().h_full().child(div().w(px(8.)).h_full().bg(primary)).child(
                        div()
                            .flex_1()
                            .h_full()
                            .child(div().w(relative(ratio)).h_full().bg(primary)),
                    ),
                ),
        )
        .child(
            div().absolute().top(px(4.)).left(px(8.)).right(px(8.)).child(
                div()
                    .absolute()
                    .left(relative(ratio))
                    .ml(px(-8.))
                    .size(px(16.))
                    .rounded_full()
                    .border_2()
                    .border_color(primary)
                    .bg(theme.background)
                    .shadow(vec![BoxShadow {
                        color: theme.foreground.opacity(0.12),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                        inset: false,
                    }]),
            ),
        )
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            down(event.position, None, window, cx)
        })
        .on_drag(SliderDrag(id), |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move::<SliderDrag>(move |event, window, cx| {
            if event.drag(cx).0 == drag_id {
                moved(event.event.position, Some(event.bounds), window, cx)
            }
        })
}

#[cfg(test)]
mod tests {
    use super::Range;

    #[test]
    fn values_snap_to_their_step() {
        let range = Range {
            min: 50.,
            max: 200.,
            step: 5.,
        };
        assert_eq!(range.snap(0.), 50.);
        assert_eq!(range.snap(1.), 200.);
        assert_eq!(range.snap(0.335), 100.);
        assert_eq!(range.snap(2.), 200.);
    }
}
