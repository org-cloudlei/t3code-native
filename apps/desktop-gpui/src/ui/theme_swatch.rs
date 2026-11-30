//! `ThemePreviewCircle`: a theme's blurred preview disc, for the Appearance cards and the
//! command palette's theme rows.

use crate::theme::{self, Appearance, Preview};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `size` is the circle's outer size; `bordered` adds the 2px `border-background` ring the
/// cards draw (the palette's `size-3 border-0` swatches have none).
pub fn circle(preview: &Preview, mode: Appearance, size: f32, bordered: bool, cx: &mut App) -> Div {
    let border = if bordered { 2. } else { 0. };
    let inner = size - border * 2.;
    let image = theme::preview_image(preview, mode, inner, cx);
    let shadow = BoxShadow {
        color: hsla(0., 0., 0., if mode.is_dark() { 0.18 } else { 0.08 }),
        offset: point(px(0.), px(1.)),
        blur_radius: px(2.),
        spread_radius: px(0.),
        inset: false,
    };
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .when(bordered, |d| {
            d.border_2().border_color(cx.theme().background)
        })
        .shadow(vec![shadow])
        .child(img(image).size(px(inner)).rounded_full())
}
