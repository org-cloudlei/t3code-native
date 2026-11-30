//! Popup pieces shared by menus and popovers: `ui/menu.tsx` (`MenuPopup`, `MenuItem`) and
//! `ui/popover.tsx`, on the `dropdown-glass` surface from `apps/web/src/index.css`.

use super::widgets::Typography;
use gpui_kit::component::{ActiveTheme, Selectable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// Any element as a popover trigger. It shows pressed (`data-pressed:bg-accent`) while open.
#[derive(IntoElement)]
pub struct Trigger {
    element: Stateful<Div>,
    open: bool,
    tooltip: Option<SharedString>,
}

pub fn trigger(element: Stateful<Div>) -> Trigger {
    Trigger {
        element,
        open: false,
        tooltip: None,
    }
}

impl Trigger {
    /// A tooltip shown only while the popup is closed, as base-ui does.
    pub fn tooltip(mut self, label: impl Into<SharedString>) -> Self {
        self.tooltip = Some(label.into());
        self
    }
}

impl Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let accent = cx.theme().accent;
        let tooltip = self.tooltip.filter(|_| !self.open);
        self.element
            .when(self.open, |e| e.bg(accent))
            .when_some(tooltip, |e, label| e.tooltip(super::widgets::tip(label)))
    }
}

/// `dropdown-glass` flattened onto the page background, for surfaces that don't use
/// [`glass_backdrop`] yet: the popover color at the share it covers the blurred page with.
pub fn glass(cx: &App) -> Hsla {
    let theme = cx.theme();
    theme.background.blend(glass_fill(cx))
}

/// `--glass-opacity` (`glassOpacity`, 80% by default).
pub fn glass_opacity(cx: &App) -> f32 {
    cx.try_global::<crate::state::Stores>()
        .and_then(|stores| {
            stores
                .prefs
                .read(cx)
                .prefs
                .client
                .get("glassOpacity")
                .and_then(serde_json::Value::as_f64)
        })
        .map_or(0.8, |v| (v as f32 / 100.).clamp(0.4, 1.))
}

/// `--glass-blur`, which a fully opaque glass drops.
fn glass_blur(cx: &App, blur: f32) -> Pixels {
    if glass_opacity(cx) >= 1. { px(0.) } else { px(blur) }
}

/// `dropdown-glass`'s fill: the popover color at 18% over itself at `--glass-opacity`.
pub fn glass_fill(cx: &App) -> Hsla {
    cx.theme().popover.opacity(0.18 + 0.82 * glass_opacity(cx))
}

/// `dropdown-glass`: what is beneath blurred by `--glass-blur` and saturated by
/// `--glass-saturation` (12px and 1.14, or 16px and 1.08 when dark), under [`glass_fill`].
pub fn glass_backdrop<E: Styled>(element: E, cx: &App) -> E {
    let dark = cx.theme().is_dark();
    element
        .backdrop_blur(glass_blur(cx, if dark { 16. } else { 12. }))
        .backdrop_saturate(if dark { 1.08 } else { 1.14 })
        .bg(glass_fill(cx))
}

/// The composer's glass (`ComposerSurface`'s `before:` layer and attached banners): the
/// composer surface at `--glass-opacity` over the blurred timeline.
pub fn composer_glass<E: Styled>(element: E, cx: &App) -> E {
    let dark = cx.theme().is_dark();
    let composer = crate::theme::extra(cx).composer;
    element
        .backdrop_blur(glass_blur(cx, if dark { 16. } else { 12. }))
        .backdrop_saturate(if dark { 1.08 } else { 1.14 })
        .bg(Hsla {
            a: glass_opacity(cx),
            ..composer
        })
}

/// `dialog-glass`: the page at `--glass-opacity` over what is beneath, blurred and saturated.
pub fn dialog_glass<E: Styled>(element: E, cx: &App) -> E {
    let theme = cx.theme();
    let dark = theme.is_dark();
    element
        .backdrop_blur(glass_blur(cx, if dark { 16. } else { 12. }))
        .backdrop_saturate(if dark { 1.08 } else { 1.14 })
        .bg(theme.background.opacity(glass_opacity(cx)))
}

/// `dialog-backdrop`: the page at 60% (64% dark) over everything blurred by 4px.
pub fn dialog_backdrop<E: Styled>(element: E, cx: &App) -> E {
    let theme = cx.theme();
    element
        .backdrop_blur(px(4.))
        .bg(theme.background.opacity(if theme.is_dark() { 0.64 } else { 0.6 }))
}

/// `dropdown-glass`'s border.
pub fn glass_border(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(0.1)
}

/// `dropdown-glass` with the popup shadow.
pub fn surface(cx: &App) -> Div {
    let theme = cx.theme();
    let dark = theme.is_dark();
    glass_backdrop(v_flex(), cx)
        .rounded(px(8.))
        .border_1()
        .border_color(glass_border(cx))
        .text_color(theme.popover_foreground)
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., if dark { 0.8 } else { 0.55 }),
            offset: point(px(0.), px(if dark { 18. } else { 16. })),
            blur_radius: px(if dark { 44. } else { 40. }),
            spread_radius: px(-18.),
            inset: false,
        }])
}

/// `MenuPopup`: at least 10rem wide with a 4px inset around the items.
pub fn menu(cx: &App) -> Div {
    surface(cx).min_w(px(160.)).p_1()
}

/// `MenuItem`: a 28px row with a 16px icon slot, highlighted on hover.
pub fn item(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let accent_foreground = theme.accent_foreground;
    div()
        .id(id.into())
        .flex()
        .items_center()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .gap_2()
        .rounded(px(4.))
        .tw_sm()
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(accent).text_color(accent_foreground))
}

/// `MenuGroupLabel`.
pub fn label(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px_2()
        .py_1p5()
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// `MenuSeparator`.
pub fn separator(cx: &App) -> Div {
    div().mx_2().my_1().h_px().bg(cx.theme().border)
}
