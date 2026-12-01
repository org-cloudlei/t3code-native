//! Modal dialogs: `ui/dialog.tsx` and `ui/alert-dialog.tsx` on the `dialog-glass` and
//! `dialog-backdrop` surfaces from `apps/web/src/index.css`, the default-size `ui/button.tsx`
//! variants their footers use, and `ConfirmDialogHost`, which answers `api.dialogs.confirm`.

use crate::i18n::t_jsx;
use super::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;

/// `shadow-xs` in `color`.
fn shadow_xs(color: Hsla) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(1.)),
        blur_radius: px(2.),
        spread_radius: px(0.),
        inset: false,
    }
}

/// `inset-shadow-[0_1px_white/16%]`, the lit top edge of filled buttons.
fn lit_edge() -> BoxShadow {
    BoxShadow {
        color: white().opacity(0.16),
        offset: point(px(0.), px(1.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }
}

/// The fill and border of bordered controls (`outline` buttons, inputs).
pub fn control_fill(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        // Flattened onto the dialog: GPUI draws the control's shadow under its whole box.
        theme.background.blend(theme.input.opacity(0.32))
    } else {
        theme.background
    }
}

/// The `shadow-xs/5` bordered controls cast.
pub fn control_shadow() -> Vec<BoxShadow> {
    vec![shadow_xs(hsla(0., 0., 0., 0.05))]
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Primary,
    Destructive,
    Outline,
    /// `destructive-outline`: an outline button in the destructive color.
    DestructiveOutline,
    /// `ghost`.
    Ghost,
    GhostMuted,
}

/// `Button` at its default size: 32px tall, 11px across, a 16px icon.
pub fn button(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    variant: Variant,
    cx: &App,
) -> Stateful<Div> {
    button_with(id, icon, label, variant, true, cx)
}

/// `button`, or its `disabled` form: 64% opaque with no hover or pointer.
pub fn button_with(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let dark = theme.is_dark();
    let label: SharedString = label.into();
    let base = h_flex()
        .id(id.into())
        .flex_none()
        .h(px(32.))
        .px(px(11.))
        .gap_2()
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(transparent_black())
        .tw_sm()
        .font_weight(FontWeight::MEDIUM)
        .when(enabled, |b| b.cursor_pointer())
        .when(!enabled, |b| b.opacity(0.64));
    let (text, icon_color) = match variant {
        Variant::Primary => (theme.primary_foreground, theme.primary_foreground),
        Variant::Destructive => (white(), white()),
        Variant::Outline => (theme.foreground, theme.muted_foreground),
        Variant::DestructiveOutline => (theme.danger, theme.danger),
        Variant::Ghost => (theme.foreground, theme.muted_foreground),
        Variant::GhostMuted => (theme.muted_foreground, theme.muted_foreground),
    };
    let accent = theme.accent;
    let foreground = theme.foreground;
    let styled = match variant {
        Variant::Primary | Variant::Destructive => {
            let fill = if variant == Variant::Primary {
                theme.primary
            } else {
                theme.danger
            };
            base.bg(fill)
                .border_color(fill)
                .when(enabled, |b| {
                    b.shadow(vec![shadow_xs(fill.opacity(0.24)), lit_edge()])
                        .hover(move |s| s.bg(fill.opacity(0.9)))
                })
        }
        Variant::DestructiveOutline => {
            let danger = theme.danger;
            let rest = if dark { control_fill(cx) } else { theme.popover };
            base.border_color(theme.input)
                .bg(rest)
                .when(enabled, |b| {
                    b.shadow(control_shadow()).hover(move |s| {
                        s.bg(rest.blend(danger.opacity(0.04)))
                            .border_color(danger.opacity(0.32))
                    })
                })
        }
        Variant::Ghost => base.when(enabled, |b| b.hover(move |s| s.bg(accent))),
        Variant::Outline => {
            let hover = if dark {
                theme.background.blend(theme.input.opacity(0.64))
            } else {
                theme.popover.blend(accent.opacity(0.5))
            };
            base.border_color(theme.input)
                .bg(if dark {
                    control_fill(cx)
                } else {
                    theme.popover
                })
                .when(enabled, |b| b.shadow(control_shadow()).hover(move |s| s.bg(hover)))
        }
        Variant::GhostMuted => {
            base.when(enabled, |b| b.hover(move |s| s.bg(accent).text_color(foreground)))
        }
    };
    styled
        .text_color(text)
        .children(icon.map(|icon| {
            lucide(icon)
                .size(px(16.))
                .mx(px(-2.))
                .text_color(if variant == Variant::GhostMuted {
                    text
                } else {
                    icon_color
                })
        }))
        .when(!label.is_empty(), |b| b.child(label))
}

/// `dialog-backdrop` over the window, holding a popup in its middle (`DialogViewport`).
pub fn overlay(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let overlay = div()
        .id(id.into())
        .absolute()
        .inset_0()
        .occlude()
        .p_4()
        .flex()
        .flex_col()
        .items_center()
        .justify_center();
    super::popup::dialog_backdrop(overlay, cx)
}

/// `DialogPopup` on `dialog-glass`: a 16px-round card at most `max_width` wide.
pub fn popup(id: impl Into<ElementId>, max_width: f32, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let dark = theme.is_dark();
    let shadow = if dark {
        vec![
            BoxShadow {
                color: white().opacity(0.04),
                offset: point(px(0.), px(1.)),
                blur_radius: px(0.),
                spread_radius: px(0.),
                inset: true,
            },
            BoxShadow {
                color: hsla(0., 0., 0., 0.9),
                offset: point(px(0.), px(24.)),
                blur_radius: px(72.),
                spread_radius: px(-20.),
                inset: false,
            },
        ]
    } else {
        vec![BoxShadow {
            color: hsla(0., 0., 0., 0.65),
            offset: point(px(0.), px(24.)),
            blur_radius: px(64.),
            spread_radius: px(-24.),
            inset: false,
        }]
    };
    v_flex()
        .id(id.into())
        .relative()
        .w_full()
        .max_w(px(max_width))
        .max_h_full()
        .rounded(px(16.))
        .border_1()
        .border_color(if dark {
            white().opacity(0.08)
        } else {
            theme.foreground.opacity(0.1)
        })
        .map(|d| super::popup::dialog_glass(d, cx))
        .shadow(shadow)
        .text_color(theme.popover_foreground)
        .tw_base()
        .on_click(|_, _, cx| cx.stop_propagation())
}

/// `DialogHeader` with its title (`text-xl font-semibold leading-snug`) and description.
pub fn header(title: impl Into<SharedString>, description: Option<SharedString>, cx: &App) -> Div {
    v_flex()
        .gap_2()
        .p_6()
        .child(
            div()
                .tw(20., 27.5)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .children(description.map(|text| {
            div()
                .tw_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        }))
}

/// `DialogFooter`: a muted strip under a top border, its buttons at the end.
pub fn footer(cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_wrap()
        .justify_end()
        .gap_2()
        .px_6()
        .py_4()
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.muted.opacity(0.72))
        .rounded_b(px(15.))
}

/// The popup's close button (`DialogPopup showCloseButton`).
pub fn close_button(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    div()
        .id(id.into())
        .absolute()
        .top_2()
        .right_2()
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(move |s| s.bg(accent))
        .child(
            lucide(Lucide::X)
                .size(px(16.))
                .text_color(theme.muted_foreground),
        )
}

pub type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A pending `api.dialogs.confirm`: the question, what it means, and what confirming does.
#[derive(Clone)]
pub struct Confirm {
    pub title: SharedString,
    pub description: Option<SharedString>,
    pub destructive: bool,
    pub on_confirm: Handler,
}

/// `ConfirmDialogHost`: the question in an `AlertDialog` with Cancel and Confirm. Cancel holds
/// the initial focus, so Enter cancels as Escape does.
pub fn confirm(
    confirm: &Confirm,
    focus: &FocusHandle,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let on_close = Rc::new(on_close);
    let on_confirm = confirm.on_confirm.clone();
    let cancel = {
        let on_close = on_close.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| on_close(window, cx)
    };
    let accept = {
        let on_close = on_close.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_close(window, cx);
            on_confirm(window, cx);
        }
    };
    let keys = on_close.clone();
    overlay("confirm-dialog", cx)
        .track_focus(focus)
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "escape" | "enter") {
                cx.stop_propagation();
                keys(window, cx);
            }
        })
        .on_click(cancel.clone())
        .child(
            popup("confirm-popup", 512., cx)
                .child(header(
                    confirm.title.clone(),
                    confirm.description.clone(),
                    cx,
                ))
                .child(
                    footer(cx)
                        .child(
                            button("confirm-cancel", None, t_jsx("Cancel"), Variant::Outline, cx)
                                .on_click(cancel),
                        )
                        .child(
                            button(
                                "confirm-accept",
                                None,
                                t_jsx("Confirm"),

                                if confirm.destructive {
                                    Variant::Destructive
                                } else {
                                    Variant::Primary
                                },
                                cx,
                            )
                            .on_click(accept),
                        ),
                ),
        )
}
