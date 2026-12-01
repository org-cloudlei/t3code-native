//! The settings page parts at the sizes the web renders them: `settingsLayout.tsx`
//! (`SettingsSection`, `SettingsRow`, `SettingResetButton`), `SettingsGroup.tsx`,
//! `AdvancedSettings.tsx`, `SettingInheritance.tsx`, and the `ui/switch`, `ui/select`,
//! `ui/button`, `ui/input` and `ui/kbd` primitives they use.

use crate::i18n::{t, t_ctx_with, t_with};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;

pub type Pick = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;
pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// `shadow-xs/5`.
pub fn shadow_xs() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0., 0., 0., 0.05),
        offset: point(px(0.), px(1.)),
        blur_radius: px(2.),
        spread_radius: px(0.),
        inset: false,
    }]
}

fn shadow_sm() -> Vec<BoxShadow> {
    let color = hsla(0., 0., 0., 0.05);
    vec![
        BoxShadow {
            color,
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
            inset: false,
        },
        BoxShadow {
            color,
            offset: point(px(0.), px(1.)),
            blur_radius: px(2.),
            spread_radius: px(-1.),
            inset: false,
        },
    ]
}

/// The fill of bordered controls: the page in light mode, `input/32` in dark. GPUI draws a
/// shadow under the whole box, so translucent fills that cast one are flattened onto the card
/// they sit on.
pub fn control_bg(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        card_bg(cx).blend(theme.input.opacity(0.32))
    } else {
        theme.background
    }
}

/// `SettingsGroup`'s `bg-card/40` over the page.
fn card_bg(cx: &App) -> Hsla {
    cx.theme().background.blend(crate::theme::extra(cx).card.opacity(0.4))
}

/// `WorkspacePageContainer` (readable width) inside the page's scrollbar gutters.
pub fn page() -> Div {
    v_flex()
        .w_full()
        .max_w(px(896.))
        .mx_auto()
        .px_6()
        .pt_6()
        .pb_12()
        .gap_8()
}

/// The grouped card (`SettingsGroup`): rows divided by `border-border/50`.
pub fn group(children: Vec<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    let divider = theme.border.opacity(0.5);
    v_flex()
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .bg(card_bg(cx))
        .shadow(shadow_xs())
        .children(children.into_iter().enumerate().map(|(index, child)| {
            div()
                .when(index > 0, |d| d.border_t_1().border_color(divider))
                .child(child)
        }))
}

#[derive(IntoElement)]
pub struct Section {
    title: SharedString,
    icon: Option<AnyElement>,
    title_action: Option<AnyElement>,
    header_action: Option<AnyElement>,
    plain: bool,
    hidden_title: bool,
    children: Vec<AnyElement>,
}

pub fn section(title: impl Into<SharedString>) -> Section {
    Section {
        title: title.into(),
        icon: None,
        title_action: None,
        header_action: None,
        plain: false,
        hidden_title: false,
        children: Vec::new(),
    }
}

impl Section {
    pub fn icon(mut self, element: impl IntoElement) -> Self {
        self.icon = Some(element.into_any_element());
        self
    }

    pub fn title_action(mut self, element: impl IntoElement) -> Self {
        self.title_action = Some(element.into_any_element());
        self
    }

    pub fn header_action(mut self, element: impl IntoElement) -> Self {
        self.header_action = Some(element.into_any_element());
        self
    }

    /// `variant="plain"`: children stack without a card.
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    pub fn hidden_title(mut self) -> Self {
        self.hidden_title = true;
        self
    }
}

impl ParentElement for Section {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Section {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let foreground = cx.theme().foreground;
        let body = if self.plain {
            v_flex().gap_1().children(self.children)
        } else {
            group(self.children, cx)
        };
        v_flex()
            .gap(px(10.))
            .when(!self.hidden_title, |v| {
                v.child(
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
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .tw_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(foreground)
                                        .children(self.icon)
                                        .child(self.title),
                                )
                                .children(self.title_action),
                        )
                        .children(self.header_action.map(|action| {
                            h_flex()
                                .min_h(px(28.))
                                .min_w(px(28.))
                                .justify_end()
                                .child(action)
                        })),
                )
            })
            .child(body)
    }
}

#[derive(IntoElement)]
pub struct Row {
    id: SharedString,
    title: AnyElement,
    after_title: Vec<AnyElement>,
    description: Option<AnyElement>,
    status: Option<AnyElement>,
    control: Option<AnyElement>,
    select: Option<Select>,
    marker: Option<AnyElement>,
    reset: Option<Action>,
    children: Vec<AnyElement>,
}

pub fn row(id: impl Into<SharedString>, title: impl IntoElement) -> Row {
    Row {
        id: id.into(),
        title: title.into_any_element(),
        after_title: Vec::new(),
        description: None,
        status: None,
        control: None,
        select: None,
        marker: None,
        reset: None,
        children: Vec::new(),
    }
}

impl Row {
    pub fn desc(mut self, text: impl IntoElement) -> Self {
        self.description = Some(text.into_any_element());
        self
    }

    pub fn status(mut self, element: impl IntoElement) -> Self {
        self.status = Some(element.into_any_element());
        self
    }

    pub fn control(mut self, element: impl IntoElement) -> Self {
        self.control = Some(element.into_any_element());
        self
    }

    /// A select as the control, still open to the `control_*` adjustments below.
    pub fn select(mut self, select: Select) -> Self {
        self.select = Some(select);
        self
    }

    fn map_select(mut self, f: impl FnOnce(Select) -> Select) -> Self {
        self.select = self.select.map(f);
        self
    }

    pub fn control_width(self, width: f32) -> Self {
        self.map_select(|s| s.width(width))
    }

    pub fn control_label(self, label: Option<impl Into<SharedString>>) -> Self {
        self.map_select(|s| match label {
            Some(label) => s.label(label),
            None => s,
        })
    }

    pub fn control_leading(self, element: impl IntoElement) -> Self {
        self.map_select(|s| s.leading(element))
    }

    pub fn control_menu_width(self, width: f32) -> Self {
        self.map_select(|s| s.menu_width(width))
    }

    pub fn select_check(self) -> Self {
        self.map_select(Select::check)
    }

    pub fn control_auto_width(self) -> Self {
        self.map_select(Select::auto_width)
    }

    pub fn after_title(mut self, element: impl IntoElement) -> Self {
        self.after_title.push(element.into_any_element());
        self
    }

    /// The inheritance marker, shown on hover (`SettingInheritance`).
    pub fn marker(mut self, element: impl IntoElement) -> Self {
        self.marker = Some(element.into_any_element());
        self
    }

    /// A reset button while the value differs from its default.
    pub fn reset(
        mut self,
        changed: bool,
        on_reset: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        if changed {
            self.reset = Some(Rc::new(on_reset));
        }
        self
    }
}

impl ParentElement for Row {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Row {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let group_name = SharedString::from(format!("settings-row-{}", self.id));
        let has_children = !self.children.is_empty();
        let reset = self.reset.map(|on_reset| {
            micro_button(
                SharedString::from(format!("reset-{}", self.id)),
                Lucide::Undo2,
                cx,
            )
            .tooltip(tip(t("Reset to default")))
            .on_click(move |_, window, cx| on_reset(window, cx))
        });
        let marker_group = group_name.clone();
        v_flex()
            .group(group_name)
            .w_full()
            .px_4()
            .map(|d| {
                if has_children {
                    d.pt_3().pb_1()
                } else {
                    d.py_3()
                }
            })
            .child(
                h_flex()
                    .w_full()
                    .gap_8()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                h_flex()
                                    .min_h(px(20.))
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .tw_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(self.title),
                                    )
                                    .children(self.after_title)
                                    .children(self.marker.map(|marker| {
                                        div()
                                            .size(px(20.))
                                            .flex_none()
                                            .opacity(0.)
                                            .group_hover(marker_group, |s| s.opacity(1.))
                                            .child(marker)
                                    }))
                                    .children(reset),
                            )
                            .children(self.description.map(|description| {
                                div()
                                    .max_w(px(672.))
                                    .tw_xs()
                                    .line_height(px(18.))
                                    .text_color(theme.muted_foreground)
                                    .child(description)
                            }))
                            .children(self.status.map(|status| {
                                div()
                                    .pt_0p5()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(status)
                            })),
                    )
                    .children(
                        self.control
                            .or(self.select.map(IntoElement::into_any_element))
                            .map(|control| {
                                h_flex().flex_none().gap_2().justify_end().child(control)
                            }),
                    ),
            )
            .children(self.children)
    }
}

/// `Button size="icon-micro" variant="ghost-muted"`.
pub fn micro_button(id: impl Into<ElementId>, icon: Lucide, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let foreground = theme.foreground;
    div()
        .id(id.into())
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_color(theme.muted_foreground)
        .hover(move |s| s.bg(accent).text_color(foreground))
        .child(lucide(icon).size(px(12.)))
}

/// `ui/switch.tsx` at its `sm` breakpoint: a 30x18 track around a 14px thumb.
pub fn switch(
    id: impl Into<ElementId>,
    checked: bool,
    enabled: bool,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let thumb = if !checked && theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.background
    };
    div()
        .id(id.into())
        .flex_none()
        .w(px(30.))
        .h(px(18.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(if checked { theme.primary } else { theme.input })
        .when(checked, |d| d.justify_end())
        .child(
            div()
                .size(px(14.))
                .rounded_full()
                .bg(thumb)
                .shadow(shadow_sm()),
        )
        .map(|d| {
            if enabled {
                d.cursor_pointer()
                    .on_click(move |_, window, cx| on_toggle(!checked, window, cx))
            } else {
                d.opacity(0.64)
            }
        })
}

#[derive(Clone)]
pub struct Choice {
    pub value: SharedString,
    pub label: SharedString,
    pub icon: Option<Lucide>,
    pub hint: Option<SharedString>,
}

pub fn choice(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Choice {
    Choice {
        value: value.into(),
        label: label.into(),
        icon: None,
        hint: None,
    }
}

impl Choice {
    pub fn icon(mut self, icon: Lucide) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

/// `ui/select.tsx` at `size="sm"`: a bordered trigger with the current label and a chevron,
/// opening an end-aligned list.
#[derive(IntoElement)]
pub struct Select {
    id: SharedString,
    choices: Rc<Vec<Choice>>,
    current: SharedString,
    label: Option<SharedString>,
    leading: Option<AnyElement>,
    width: Option<Pixels>,
    /// `shrink-0 whitespace-nowrap`: exactly as wide as the label, with no row minimum.
    fit: bool,
    menu_width: Option<Pixels>,
    check: bool,
    enabled: bool,
    /// `size="xs"`: 24px tall, 12px text.
    xs: bool,
    on_pick: Pick,
}

pub fn select(
    id: impl Into<SharedString>,
    choices: Vec<Choice>,
    current: impl Into<SharedString>,
    on_pick: impl Fn(SharedString, &mut Window, &mut App) + 'static,
) -> Select {
    Select {
        id: id.into(),
        choices: Rc::new(choices),
        current: current.into(),
        label: None,
        leading: None,
        // A settings row's `[data-slot=select-trigger]:min-w-40` over `w-auto`: it grows with a
        // longer label (a translation) instead of truncating it.
        width: None,
        fit: false,
        menu_width: None,
        check: false,
        enabled: true,
        xs: false,
        on_pick: Rc::new(on_pick),
    }
}

impl Select {
    /// What the trigger shows when it is not the current choice's label.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// `w-auto`: as wide as the label, but no narrower than the row's 160px minimum.
    pub fn auto_width(mut self) -> Self {
        self.width = None;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(px(width));
        self
    }

    /// The composer-control pickers in settings (`TraitsPicker`): the label's own width, and no
    /// chevron.
    pub fn fit_width(mut self) -> Self {
        self.width = None;
        self.fit = true;
        self
    }

    pub fn menu_width(mut self, width: f32) -> Self {
        self.menu_width = Some(px(width));
        self
    }

    /// A check beside the current item, like the send-shortcut list.
    pub fn check(mut self) -> Self {
        self.check = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn xs(mut self) -> Self {
        self.xs = true;
        self
    }
}

impl RenderOnce for Select {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let current = self.choices.iter().find(|c| c.value == self.current);
        let label = self
            .label
            .clone()
            .or_else(|| current.map(|c| c.label.clone()))
            .unwrap_or_default();
        let leading = self.leading.or_else(|| {
            current.and_then(|c| c.icon).map(|icon| {
                lucide(icon)
                    .size(px(14.))
                    .text_color(theme.muted_foreground)
                    .into_any_element()
            })
        });
        let width = self.width.unwrap_or(px(160.));
        let xs = self.xs;
        let trigger = h_flex()
            .id(SharedString::from(format!("{}-trigger", self.id)))
            .h(px(if xs { 24. } else { 28. }))
            .map(|d| match self.width {
                Some(width) => d.w(width),
                None if self.fit => d.flex_none(),
                None => d.min_w(px(160.)),
            })
            .pl(px(if xs { 7. } else { 9. }))
            // A composer control (`TraitsPicker`) has no chevron, so it pads both sides alike.
            .pr(px(if self.fit { 9. } else if xs { 3. } else { 5. }))
            .gap(px(if xs { 4. } else { 6. }))
            .rounded(px(if xs { 6. } else { 8. }))
            .border_1()
            .border_color(theme.input)
            .bg(control_bg(cx))
            .shadow(shadow_xs())
            .map(|d| if xs { d.tw_xs() } else { d.tw_sm() })
            .text_color(theme.foreground)
            .children(leading)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(!self.fit, |d| {
                d.child(
                    lucide(Lucide::ChevronDown)
                        .size(px(14.))
                        .flex_none()
                        .text_color(theme.muted_foreground.opacity(0.7)),
                )
            });
        if !self.enabled {
            return div().opacity(0.64).child(trigger).into_any_element();
        }
        let accent = theme.accent;
        let trigger = trigger
            .cursor_pointer()
            .hover(move |s| s.bg(accent.opacity(0.5)));
        let choices = self.choices;
        let selected = self.current;
        let on_pick = self.on_pick;
        let check = self.check;
        let menu_width = self.menu_width.unwrap_or(width);
        Popover::new(SharedString::from(format!("{}-popover", self.id)))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                popup::surface(cx)
                    .min_w(menu_width)
                    .p_1()
                    .children(choices.iter().enumerate().map(|(index, choice)| {
                        let is_current = choice.value == selected;
                        let value = choice.value.clone();
                        let on_pick = on_pick.clone();
                        let popover = popover.clone();
                        popup::item(SharedString::from(format!("choice-{index}")), cx)
                            .when(is_current, |d| d.bg(theme.foreground.opacity(0.08)))
                            .when(choice.hint.is_some(), |d| d.items_start())
                            .children(choice.icon.map(|icon| {
                                lucide(icon)
                                    .size(px(16.))
                                    .flex_none()
                                    .text_color(theme.muted_foreground)
                            }))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .when(choice.hint.is_some(), |d| {
                                                d.font_weight(FontWeight::MEDIUM)
                                            })
                                            .child(choice.label.clone()),
                                    )
                                    .children(choice.hint.clone().map(|hint| {
                                        div().tw_xs().text_color(theme.muted_foreground).child(hint)
                                    })),
                            )
                            .when(check && is_current, |d| {
                                d.child(lucide(Lucide::Check).size(px(16.)).flex_none())
                            })
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                on_pick(value.clone(), window, cx);
                            })
                    }))
            })
            .into_any_element()
    }
}

/// `Button variant="outline" size="sm"`.
pub fn outline_button(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    outline_button_sized(id, icon, label, enabled, 16., cx)
}

/// `size="xs"`: 24px tall, 12px text, 14px icons.
pub fn outline_button_xs(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    outline_button_sized(id, icon, label, enabled, 14., cx)
        .h(px(24.))
        .px(px(7.))
        .tw_xs()
}

fn outline_button_sized(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    enabled: bool,
    icon_size: f32,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let label: SharedString = label.into();
    h_flex()
        .id(id.into())
        .flex_none()
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(if theme.is_dark() {
            control_bg(cx)
        } else {
            theme.popover
        })
        .shadow(shadow_xs())
        .tw_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .children(icon.map(|icon| {
            lucide(icon)
                .size(px(icon_size))
                .mx(px(-2.))
                .text_color(theme.muted_foreground)
        }))
        .when(!label.is_empty(), |d| d.child(label))
        .map(|d| {
            if enabled {
                d.cursor_pointer().hover(move |s| s.bg(accent.opacity(0.5)))
            } else {
                d.opacity(0.64)
            }
        })
}

/// `Button variant="outline" size="icon-sm"`; `color` tints the icon, as `destructive-outline`
/// does.
pub fn outline_icon_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    icon_size: f32,
    color: Option<Hsla>,
    cx: &App,
) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    outline_button(id, None, "", true, cx)
        .w(px(28.))
        .px_0()
        .justify_center()
        .child(
            lucide(icon)
                .size(px(icon_size))
                .text_color(color.unwrap_or(muted)),
        )
}

/// `Button variant="ghost-muted" size="xs"`.
pub fn ghost_button(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    icon_size: f32,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let foreground = theme.foreground;
    h_flex()
        .id(id.into())
        .flex_none()
        .h(px(24.))
        .px(px(7.))
        .gap(px(6.))
        .rounded(px(8.))
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(accent).text_color(foreground))
        .children(icon.map(|icon| lucide(icon).size(px(icon_size)).mx(px(-2.))))
        .child(label.into())
}

/// `Button variant="ghost-muted"` at a square size.
pub fn ghost_icon_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    size: f32,
    icon_size: f32,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let foreground = theme.foreground;
    div()
        .id(id.into())
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .text_color(theme.muted_foreground)
        .hover(move |s| s.bg(accent).text_color(foreground))
        .child(lucide(icon).size(px(icon_size)))
}

/// A text field in the `ui/input` frame. `small` is `size="sm"`.
pub fn input_field(state: &Entity<InputState>, width: f32, small: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let height = if small { 26. } else { 30. };
    let frame = div()
        .w(px(width + 2.))
        .flex_none()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(control_bg(cx))
        .shadow(shadow_xs());
    super::super::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx)
        .child(
            Input::new(state)
                .appearance(false)
                .h(px(height))
                .px(px(if small { 9. } else { 11. }))
                .py_0()
                .text_size(px(14.)),
        )
}

pub use super::super::widgets::kbd;

/// A small pill (`ui/badge.tsx`).
pub fn badge(text: impl Into<SharedString>, size: f32, color: Hsla, background: Hsla) -> Div {
    div()
        .flex_none()
        .px_1p5()
        .rounded(px(4.))
        .bg(background)
        .text_size(px(size))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(text.into())
}

/// `AdvancedSettings`: a 40px fold at the end of a card.
pub fn advanced(
    id: impl Into<ElementId>,
    open: bool,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
    rows: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let foreground = theme.foreground;
    let divider = theme.border.opacity(0.5);
    v_flex()
        .child(
            h_flex()
                .id(id.into())
                .min_h(px(40.))
                .w_full()
                .px_4()
                .gap(px(6.))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(move |s| s.text_color(foreground))
                .child(
                    lucide(if open {
                        Lucide::ChevronDown
                    } else {
                        Lucide::ChevronRight
                    })
                    .size(px(14.)),
                )
                .child(t("Advanced"))
                .on_click(move |_, window, cx| on_toggle(window, cx)),
        )
        .when(open, |v| {
            v.children(
                rows.into_iter()
                    .map(|row| div().border_t_1().border_color(divider).child(row)),
            )
        })
        .into_any_element()
}

/// One link of a value's inheritance chain.
pub struct Layer {
    pub label: SharedString,
    pub value: SharedString,
    pub effective: bool,
    pub set: bool,
}

/// `SettingInheritance`: the layers button and the chain it opens.
pub fn inheritance(
    id: impl Into<SharedString>,
    summary: &'static str,
    environment: SharedString,
    layers: Vec<Layer>,
    cx: &App,
) -> AnyElement {
    let id = id.into();
    let trigger = micro_button(
        SharedString::from(format!("{id}-inherit-trigger")),
        Lucide::Layers,
        cx,
    )
    .tooltip(tip(t(summary)));
    let layers = Rc::new(layers);
    Popover::new(SharedString::from(format!("{id}-inherit")))
        .anchor(Anchor::TopLeft)
        .appearance(false)
        .trigger(popup::trigger(trigger))
        .content(move |_, _, cx| {
            let theme = cx.theme().clone();
            popup::surface(cx).w(px(320.)).px_3().py(px(10.)).child(
                v_flex()
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .pb(px(6.))
                            .tw_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child(lucide(Lucide::Server).size(px(14.)))
                            .child(environment.clone()),
                    )
                    .children(layers.iter().map(|layer| {
                        h_flex()
                            .px_2()
                            .py_1()
                            .gap_3()
                            .rounded(px(6.))
                            .tw_sm()
                            .when(layer.effective, |d| d.bg(theme.foreground.opacity(0.06)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(layer.effective, |d| {
                                        d.font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                    })
                                    .when(!layer.effective, |d| {
                                        d.text_color(theme.muted_foreground)
                                    })
                                    .child(layer.label.clone()),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .text_color(if layer.effective {
                                        theme.foreground
                                    } else if layer.set {
                                        theme.muted_foreground
                                    } else {
                                        theme.muted_foreground.opacity(0.6)
                                    })
                                    .child(
                                        div().max_w(px(128.)).truncate().child(layer.value.clone()),
                                    )
                                    .child(div().size(px(14.)).flex_none().when(
                                        layer.effective,
                                        |d| {
                                            d.child(
                                                lucide(Lucide::Check)
                                                    .size(px(14.))
                                                    .text_color(theme.primary),
                                            )
                                        },
                                    )),
                            )
                    })),
            )
        })
        .into_any_element()
}

/// Sets an input's placeholder; inputs are built once, so a locale switch sets it again.
pub fn placeholder(input: &Entity<InputState>, text: String, window: &mut Window, cx: &mut App) {
    input.update(cx, |state, cx| state.set_placeholder(text, window, cx));
}

/// The plain-text `<T>` lookups under the names the settings panes use.
pub use crate::i18n::{t_jsx as jsx, t_jsx_ctx as jsx_ctx};

/// A rich (`<T>`) message flowing as one paragraph in `color`: `<code>` spans in the mono face
/// on the muted fill (as `integrations::prose`), links underlined and reported to `on_link` by
/// their element index; a `{i}` value is `values[i - 1]`.
pub fn rich(
    id: impl Into<ElementId>,
    key: &str,
    values: &[&str],
    color: Hsla,
    on_link: impl Fn(u64, &mut Window, &mut App) + 'static,
    cx: &App,
) -> InteractiveText {
    use crate::i18n::Rich;
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Text,
        Code,
        Link(u64),
    }
    fn walk(parts: &[Rich], values: &[&str], kind: Kind, out: &mut Vec<(String, Kind)>) {
        for part in parts {
            match part {
                Rich::Text(text) => out.push((text.clone(), kind)),
                Rich::Value(index) => {
                    let value = (*index as usize).checked_sub(1).and_then(|i| values.get(i));
                    out.push((value.copied().unwrap_or_default().to_owned(), kind));
                }
                Rich::Element { tag, index, children, .. } => {
                    let kind = match tag.as_str() {
                        "code" | "kbd" => Kind::Code,
                        "a" | "Link" | "button" | "ExternalLink" | "InlineButton" => Kind::Link(*index),
                        _ => kind,
                    };
                    if kind == Kind::Code {
                        let mut inner = Vec::new();
                        walk(children, values, kind, &mut inner);
                        let code: String = inner.into_iter().map(|(text, _)| text).collect();
                        out.push((format!("\u{2009}{code}\u{2009}"), kind));
                    } else {
                        walk(children, values, kind, out);
                    }
                }
            }
        }
    }
    let theme = cx.theme();
    let mut segments = Vec::new();
    walk(&crate::i18n::t_parts(key), values, Kind::Text, &mut segments);
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut links = Vec::new();
    for (segment, kind) in segments {
        let start = text.len();
        text.push_str(&segment);
        if let Kind::Link(index) = kind {
            links.push((start..text.len(), index));
        }
        runs.push(TextRun {
            len: segment.len(),
            font: font(if kind == Kind::Code {
                theme.mono_font_family.clone()
            } else {
                theme.font_family.clone()
            }),
            color,
            background_color: (kind == Kind::Code).then_some(theme.muted),
            underline: matches!(kind, Kind::Link(_)).then_some(UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            }),
            strikethrough: None,
        });
    }
    let ranges: Vec<_> = links.iter().map(|(range, _)| range.clone()).collect();
    InteractiveText::new(id, StyledText::new(text).with_runs(runs)).on_click(ranges, move |index, window, cx| {
        if let Some((_, element)) = links.get(index) {
            on_link(*element, window, cx);
        }
    })
}

/// A rich message as a flex row's children: its text runs, and `value(i)` for each `{i}` or
/// empty element (`<DeviceToolVersions/>`) wherever it sits, so a translation may move them.
/// Edge spaces become no-break spaces, which a flex row keeps between its children.
pub fn rich_children(key: &str, mut value: impl FnMut(u64) -> AnyElement) -> Vec<AnyElement> {
    fn walk(parts: Vec<crate::i18n::Rich>, value: &mut dyn FnMut(u64) -> AnyElement, out: &mut Vec<AnyElement>) {
        for part in parts {
            match part {
                crate::i18n::Rich::Text(text) => {
                    let start = text.len() - text.trim_start_matches(' ').len();
                    let end = text.trim_end_matches(' ').len().max(start);
                    let text = format!(
                        "{}{}{}",
                        "\u{a0}".repeat(start),
                        &text[start..end],
                        "\u{a0}".repeat(text.len() - end)
                    );
                    out.push(text.into_any_element())
                }
                crate::i18n::Rich::Value(index) => out.push(value(index)),
                crate::i18n::Rich::Element { index, children, .. } if children.is_empty() => out.push(value(index)),
                crate::i18n::Rich::Element { children, .. } => walk(children, value, out),
            }
        }
    }
    let mut out = Vec::new();
    walk(crate::i18n::t_parts(key), &mut value, &mut out);
    out
}

/// `runtimeModeConfig`'s labels, two of which the web tells apart by context.
pub fn runtime_mode_label(label: &str) -> String {
    match label {
        "Supervised" => crate::i18n::t_ctx(label, "permission mode, agent asks before acting"),
        "Auto" => crate::i18n::t_ctx(label, "permission mode, provider approves routine actions"),
        label => t(label),
    }
}

/// `timestampFormat.ts`'s abbreviated units: `{count}s`, `{count}m`, `{count}h`, `{count}d`.
pub fn unit_label(count: i64, unit: char) -> String {
    let (source, context) = match unit {
        's' => ("{count}s", "seconds, abbreviated"),
        'm' => ("{count}m", "minutes, abbreviated"),
        'h' => ("{count}h", "hours, abbreviated"),
        _ => ("{count}d", "days, abbreviated"),
    };
    t_ctx_with(source, context, &[("count", &crate::i18n::number(count))])
}

/// `{n}m ago` and friends, as the archive and scheduled task rows phrase them.
pub fn ago(iso: &str) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let minutes = (chrono::Utc::now() - at.with_timezone(&chrono::Utc))
        .num_minutes()
        .max(0);
    let count = |n: i64| crate::i18n::number(n);
    match minutes {
        0 => t("just now"),
        1..=59 => t_with("{count}m ago", &[("count", &count(minutes))]),
        60..=1439 => t_with("{count}h ago", &[("count", &count(minutes / 60))]),
        _ => t_with("{count}d ago", &[("count", &count(minutes / 1440))]),
    }
}
