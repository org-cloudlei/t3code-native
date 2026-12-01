//! The parts the provider pages use beyond the settings kit: the detail pane's flat sections
//! (`[data-provider-detail] [data-slot="settings-group"]` in `index.css`), `Spinner`, and the
//! `ui/button.tsx` sizes and variants the kit does not have.

use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `SettingsGroup`'s `bg-card/40` over the page.
pub fn card_bg(cx: &App) -> Hsla {
    cx.theme()
        .background
        .blend(crate::theme::extra(cx).card.opacity(0.4))
}

/// The fill of bordered controls on a settings card.
pub fn control_bg(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        card_bg(cx).blend(theme.input.opacity(0.32))
    } else {
        theme.background
    }
}

/// `SettingsSection`'s heading: the title (with its icon and title action) and a header action.
pub fn section_header(
    title: impl Into<SharedString>,
    icon: Option<AnyElement>,
    title_action: Option<AnyElement>,
    header_action: Option<AnyElement>,
    cx: &App,
) -> Div {
    h_flex()
        .min_h(px(28.))
        .px_4()
        .gap_4()
        .items_start()
        .justify_between()
        .child(
            h_flex()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .min_h(px(28.))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .tw_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .children(icon)
                        .child(div().min_w_0().truncate().child(title.into())),
                )
                .children(title_action),
        )
        .children(header_action.map(|action| {
            h_flex()
                .min_h(px(28.))
                .min_w(px(28.))
                .flex_none()
                .justify_end()
                .child(action)
        }))
}

/// Rows divided by `border-border/50`, as a `SettingsGroup` lays them out.
pub fn divided(rows: Vec<AnyElement>, cx: &App) -> Div {
    let divider = cx.theme().border.opacity(0.5);
    v_flex().children(rows.into_iter().enumerate().map(|(index, row)| {
        div()
            .when(index > 0, |d| d.border_t_1().border_color(divider))
            .child(row)
    }))
}

/// A `SettingsSection` in the provider detail pane: its group sits flat in the pane's card.
pub fn flat_section(
    title: impl Into<SharedString>,
    icon: Option<AnyElement>,
    header_action: Option<AnyElement>,
    rows: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    v_flex()
        .gap(px(10.))
        .child(section_header(title, icon, None, header_action, cx))
        .child(divided(rows, cx))
        .into_any_element()
}

/// `Spinner`: a loader icon. It stays still; a turning one would repaint every frame.
pub fn spinner(size: f32, cx: &App) -> Icon {
    lucide(Lucide::LoaderCircle)
        .size(px(size))
        .text_color(cx.theme().muted_foreground)
}

/// `Button variant="ghost-destructive"` at a square size: muted, red on hover.
pub fn ghost_destructive_icon(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    size: f32,
    icon_size: f32,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (accent, danger) = (theme.accent, theme.danger);
    div()
        .id(id.into())
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if size <= 20. { 4. } else { 8. }))
        .cursor_pointer()
        .text_color(theme.muted_foreground)
        .hover(move |s| s.bg(accent).text_color(danger))
        .child(icon.into().size(px(icon_size)))
}

/// Lucide `trash-2`, which gpui-kit's `IconName` lacks.
pub fn trash_2() -> Icon {
    Icon::empty().path("icons/trash-2.svg")
}

/// `Button size="compact"`: 28px tall, 7px across, 12px text, 6px corners, 14px icons.
pub fn compact_button(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    variant: crate::ui::dialog::Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (text, icon_color) = match variant {
        crate::ui::dialog::Variant::Primary => (theme.primary_foreground, theme.primary_foreground),
        crate::ui::dialog::Variant::GhostMuted => (theme.muted_foreground, theme.muted_foreground),
        _ => (theme.foreground, theme.muted_foreground),
    };
    crate::ui::dialog::button_with(id, None, "", variant, enabled, cx)
        .h(px(28.))
        .px(px(7.))
        .gap(px(6.))
        .rounded(px(6.))
        .tw_xs()
        .text_color(text)
        .children(icon.map(|icon| {
            lucide(icon)
                .size(px(14.))
                .mx(px(-2.))
                .text_color(icon_color)
        }))
        .child(label.into())
}

/// A status dot (`size-1.5 rounded-full`).
pub fn dot(color: Hsla) -> Div {
    div().size(px(6.)).flex_none().rounded_full().bg(color)
}

/// `PROVIDER_STATUS_STYLES[key].dot`.
pub fn status_dot_color(key: &str, cx: &App) -> Hsla {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    match key {
        "error" => theme.danger,
        "ready" => extra.success_foreground,
        "warning" => extra.warning_foreground,
        "disabled" => theme.muted_foreground.opacity(0.5),
        _ => theme.muted_foreground,
    }
}

/// `code`: the monospace font at the surrounding size.
pub fn code(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .child(text.into())
}

/// `panes::info_button` for a tooltip that is not a `&'static str`, as translated copy is.
pub fn info_button(id: impl Into<ElementId>, tooltip: impl Into<SharedString>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (accent, foreground) = (theme.accent, theme.foreground);
    div()
        .id(id.into())
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_color(theme.muted_foreground)
        .hover(move |s| s.bg(accent).text_color(foreground))
        .tooltip(crate::ui::widgets::tip(tooltip))
        .child(lucide(Lucide::Info).size(px(14.)))
        .into_any_element()
}
