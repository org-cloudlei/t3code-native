//! Form parts the settings dialogs share: `Field`'s label over a control, full-width inputs,
//! textareas and selects at the dialog's sizes (`ui/input.tsx`, `ui/textarea.tsx`,
//! `ui/select.tsx` `size="sm"`), and `ToggleGroup`'s segmented and outline variants.

use crate::ui::dialog;
use crate::ui::popup;
use crate::ui::widgets::{Typography, input_focus_ring, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;

pub type Pick = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;
pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// `Label` (`text-sm font-medium`), with `Field`'s optional muted hint at its end.
pub fn label(text: impl Into<SharedString>, hint: Option<&str>, cx: &App) -> Div {
    h_flex()
        .items_baseline()
        .justify_between()
        .gap_2()
        .tw(14., 16.)
        .font_weight(FontWeight::MEDIUM)
        .child(text.into())
        .children(hint.map(|hint| {
            div()
                .tw(11., 14.)
                .font_weight(FontWeight::NORMAL)
                .text_color(cx.theme().muted_foreground.opacity(0.8))
                .child(hint.to_owned())
        }))
}

/// `Field`: `space-y-1.5` between the label and its control.
pub fn field(text: impl Into<SharedString>, hint: Option<&str>, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap_1p5()
        .child(label(text, hint, cx))
        .child(control)
}

/// The bordered `ui/input` frame, filled as a dialog control.
pub fn frame(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .w_full()
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow())
}

/// A full-width `Input` (30px inside its border).
pub fn input(state: &Entity<InputState>, cx: &App) -> Div {
    input_sized(state, 30., 11., cx)
}

fn input_sized(state: &Entity<InputState>, height: f32, padding: f32, cx: &App) -> Div {
    input_focus_ring(frame(cx), &state.read(cx).focus_handle(cx), cx).child(
        Input::new(state)
            .appearance(false)
            .h(px(height))
            .px(px(padding))
            .py_0()
            .text_size(px(14.)),
    )
}

/// `Textarea`: 70px at rest, growing with its text to 256px.
pub fn textarea(state: &Entity<TextareaState>, cx: &App) -> Div {
    input_focus_ring(frame(cx).px(px(7.)).py(px(3.)), &state.read(cx).focus_handle(cx), cx)
        .tw_sm()
        .child(Textarea::new(state).appearance(false).xsmall().w_full())
}

/// A read-only value in the input frame, such as a webhook URL.
pub fn readonly(text: impl Into<SharedString>, cx: &App) -> Div {
    frame(cx).child(
        div()
            .h(px(30.))
            .px(px(11.))
            .flex()
            .items_center()
            .tw_sm()
            .text_color(cx.theme().foreground)
            .child(div().truncate().child(text.into())),
    )
}

/// `SelectTrigger size="sm"` at full width, opening its list under it.
pub fn select(
    id: impl Into<SharedString>,
    items: Vec<(SharedString, SharedString)>,
    current: &str,
    enabled: bool,
    on_pick: impl Fn(SharedString, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let label = items
        .iter()
        .find(|(value, _)| value.as_ref() == current)
        .map(|(_, label)| label.clone())
        .unwrap_or_default();
    select_with(id, div().child(label), items, current, enabled, Rc::new(on_pick), cx)
}

/// `select`, with `shown` as the trigger's content.
pub fn select_with(
    id: impl Into<SharedString>,
    shown: impl IntoElement,
    items: Vec<(SharedString, SharedString)>,
    current: &str,
    enabled: bool,
    on_pick: Pick,
    cx: &App,
) -> AnyElement {
    let items = items.into_iter().map(|(value, label)| (value, label, None)).collect();
    select_described(id, shown, items, current, enabled, on_pick, cx)
}

/// `select_with` whose items may carry a muted second line (`text-xs`, at most 288px).
pub fn select_described(
    id: impl Into<SharedString>,
    shown: impl IntoElement,
    items: Vec<(SharedString, SharedString, Option<SharedString>)>,
    current: &str,
    enabled: bool,
    on_pick: Pick,
    cx: &App,
) -> AnyElement {
    let id: SharedString = id.into();
    let theme = cx.theme().clone();
    let accent = theme.accent;
    let trigger = h_flex()
        .id(SharedString::from(format!("{id}-trigger")))
        .w_full()
        .min_w_0()
        .h(px(28.))
        .pl(px(9.))
        .pr(px(7.))
        .gap(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow())
        .tw_sm()
        .text_color(theme.foreground)
        .child(div().flex_1().min_w_0().truncate().child(shown))
        .child(
            lucide(Lucide::ChevronDown)
                .size(px(14.))
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.7)),
        );
    if !enabled {
        return div().w_full().opacity(0.64).child(trigger).into_any_element();
    }
    let trigger = trigger
        .cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.5)));
    let items = Rc::new(items);
    let current = SharedString::from(current.to_owned());
    Popover::new(SharedString::from(format!("{id}-popover")))
        .anchor(Anchor::TopLeft)
        .appearance(false)
        .trigger(popup::trigger(trigger))
        .trigger_style(StyleRefinement::default().w_full())
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let theme = cx.theme().clone();
            popup::surface(cx)
                .id("form-select-list")
                .min_w(px(160.))
                .max_h(px(320.))
                .overflow_y_scroll()
                .p_1()
                .children(items.iter().enumerate().map(|(index, (value, label, description))| {
                    let (value, on_pick, popover) = (value.clone(), on_pick.clone(), popover.clone());
                    popup::item(SharedString::from(format!("item-{index}")), cx)
                        .when(value == current, |d| d.bg(theme.foreground.opacity(0.08)))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().truncate().child(label.clone()))
                                .children(description.clone().map(|description| {
                                    div()
                                        .max_w(px(288.))
                                        .truncate()
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(description)
                                })),
                        )
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            on_pick(value.clone(), window, cx);
                        })
                }))
        })
        .into_any_element()
}

/// One `Toggle` of a segmented `ToggleGroup` (`h-6 px-2.5 text-xs`).
pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    pressed: bool,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let dark = theme.is_dark();
    let (hover_bg, foreground) = (
        if dark {
            theme.input.opacity(0.32)
        } else {
            theme.background.opacity(0.55)
        },
        theme.foreground,
    );
    h_flex()
        .id(id.into())
        .h(px(24.))
        .px_2p5()
        .justify_center()
        .rounded(px(6.))
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .map(|d| {
            if pressed {
                d.bg(if dark {
                    theme.input.opacity(0.72)
                } else {
                    theme.background
                })
                .text_color(theme.foreground)
                .shadow(vec![BoxShadow {
                    color: hsla(0., 0., 0., 0.1),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(2.),
                    spread_radius: px(0.),
                    inset: false,
                }])
            } else {
                d.text_color(theme.muted_foreground)
            }
        })
        .child(label.into())
        .map(|d| {
            if !enabled {
                d.opacity(0.64)
            } else if pressed {
                d.cursor_pointer()
            } else {
                d.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).text_color(foreground))
            }
        })
}

/// The segmented `ToggleGroup` track (`gap-0.5 rounded-lg bg-input/40 p-0.5`).
pub fn segmented(children: Vec<AnyElement>, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .gap_0p5()
        .p_0p5()
        .rounded(px(8.))
        .bg(cx.theme().input.opacity(0.4))
        .children(children)
}

/// An outline `ToggleGroup` at `size="sm"`: 28px squares joined into one bordered bar.
pub fn joined_toggles(
    items: Vec<(SharedString, bool, Action)>,
    cx: &App,
) -> Div {
    let theme = cx.theme().clone();
    let dark = theme.is_dark();
    let count = items.len();
    let rest = if dark {
        theme.input.opacity(0.32)
    } else {
        theme.background
    };
    let pressed_bg = if dark { theme.input } else { theme.input.opacity(0.64) };
    let hover = if dark {
        theme.input.opacity(0.64)
    } else {
        theme.accent
    };
    h_flex()
        .flex_none()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .shadow(dialog::control_shadow())
        .overflow_hidden()
        .children(items.into_iter().enumerate().map(|(index, (label, pressed, toggle))| {
            div()
                .id(SharedString::from(format!("toggle-{index}-{label}")))
                .h(px(26.))
                .min_w(px(28.))
                .px(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .when(index + 1 < count, |d| d.border_r_1().border_color(theme.input))
                .bg(if pressed { pressed_bg } else { rest })
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .cursor_pointer()
                .when(!pressed, |d| d.hover(move |s| s.bg(hover)))
                .child(label)
                .on_click(move |_, window, cx| toggle(window, cx))
        }))
}

/// A label and description beside a switch (`flex items-center justify-between gap-4`).
pub fn switch_row(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    h_flex()
        .justify_between()
        .gap_4()
        .child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(label(title, None, cx))
                .child(muted(description, cx)),
        )
        .child(control)
}

/// `Button variant="ghost" size="icon-sm"` around any icon, such as Lucide `trash-2`.
pub fn ghost_icon(id: impl Into<ElementId>, icon: Icon, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (accent, foreground) = (theme.accent, theme.foreground);
    div()
        .id(id.into())
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .text_color(theme.muted_foreground)
        .hover(move |s| s.bg(accent).text_color(foreground))
        .child(icon.size(px(16.)))
}

/// `text-sm text-muted-foreground`.
pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .tw_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// `text-xs text-muted-foreground`.
pub fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .tw_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// `text-sm text-destructive`.
pub fn error(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .tw_sm()
        .text_color(cx.theme().danger)
        .child(text.into())
}
