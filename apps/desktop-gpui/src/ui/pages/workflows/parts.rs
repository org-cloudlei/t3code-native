//! The small pieces the workflow views share: `ui/button.tsx` at the sizes they use,
//! `WorkflowChip`, `WorkflowStateWord`, `WorkflowReferenceChip` and its mark, `SelectTrigger
//! size="sm"` with its popup, `WorkflowsEmpty` and `ProblemList`.

use crate::model::workflows::{self as model, Node, Problem, Reference, Tone};
use crate::theme;
use crate::ui::dialog::{self, Variant};
use crate::ui::pages::{self, Tone as StateTone};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;

/// `FileCode2Icon`, which gpui-kit's names lack.
pub fn file_code_icon() -> Icon {
    Icon::empty().path("icons/file-code-2.svg")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// `size="xs"`: 24px, `text-xs`, a 14px icon.
    Xs,
    /// `size="sm"`: 28px, `text-sm`, a 16px icon.
    Sm,
    /// `size="compact"`: 28px, `text-xs`, 6px corners, a 14px icon.
    Compact,
    /// `size="icon-xs"`: a 24px square around a 14px glyph.
    IconXs,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Default,
    Outline,
    Ghost,
    GhostMuted,
    GhostDestructive,
    Secondary,
}

/// `Button` in the looks and sizes the workflow views use.
pub fn button(
    id: impl Into<ElementId>,
    icon: Option<Icon>,
    label: impl Into<SharedString>,
    look: Look,
    size: Size,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let label: SharedString = label.into();
    let (height, pad, icon_size) = match size {
        Size::Xs => (24., 7., 14.),
        Size::Sm => (28., 9., 16.),
        Size::Compact => (28., 7., 14.),
        Size::IconXs => (24., 0., 14.),
    };
    let base = match look {
        Look::Default => dialog::button_with(id, None, "", Variant::Primary, enabled, cx),
        Look::Outline => dialog::button_with(id, None, "", Variant::Outline, enabled, cx),
        Look::Ghost => dialog::button_with(id, None, "", Variant::Ghost, enabled, cx),
        Look::GhostMuted => dialog::button_with(id, None, "", Variant::GhostMuted, enabled, cx),
        Look::GhostDestructive => {
            let (accent, danger) = (theme.accent, theme.danger);
            dialog::button_with(id, None, "", Variant::GhostMuted, false, cx)
                .opacity(1.)
                .text_color(theme.muted_foreground)
                .when(enabled, |b| {
                    b.cursor_pointer()
                        .hover(move |s| s.bg(accent).text_color(danger))
                })
                .when(!enabled, |b| b.opacity(0.64))
        }
        Look::Secondary => {
            let fill = theme.secondary;
            dialog::button_with(id, None, "", Variant::GhostMuted, false, cx)
                .opacity(1.)
                .bg(fill)
                .text_color(theme.secondary_foreground)
                .when(enabled, |b| {
                    b.cursor_pointer().hover(move |s| s.bg(fill.opacity(0.9)))
                })
                .when(!enabled, |b| b.opacity(0.64))
        }
    };
    let icon_color = match look {
        Look::Default => theme.primary_foreground,
        Look::Outline | Look::Ghost => theme.muted_foreground,
        Look::GhostMuted | Look::GhostDestructive => theme.muted_foreground,
        Look::Secondary => theme.secondary_foreground,
    };
    let button = base
        .h(px(height))
        .px(px(pad))
        .gap(px(6.))
        .map(|b| match size {
            Size::Sm => b.tw_sm(),
            _ => b.tw_xs(),
        })
        .when(size == Size::Compact, |b| b.rounded(px(6.)))
        .when(size == Size::IconXs, |b| b.w(px(24.)));
    button
        .children(icon.map(|icon| {
            icon.size(px(icon_size))
                .when(size != Size::IconXs, |i| i.mx(px(-2.)))
                .text_color(icon_color)
        }))
        .when(!label.is_empty(), |b| b.child(label))
}

const CHIP_TONES: [(u32, u32, u32); 5] = [
    (0x00a6f4, 0x0069a8, 0x74d4ff),
    (0x8e51ff, 0x7008e7, 0xc4b4ff),
    (0xfe9a00, 0xbb4d00, 0xffd230),
    (0x00bc7d, 0x007a55, 0x5ee9b5),
    (0xff2056, 0xc70036, 0xffa1ad),
];

/// `WorkflowChip`: which workflow a run is of, the same letters and colour wherever it shows.
pub fn chip(name: &str, cx: &App) -> Div {
    let (letters, tone) = model::chip(name);
    let (fill, light, dark) = CHIP_TONES[tone % CHIP_TONES.len()];
    let fill: Hsla = rgb(fill).into();
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(fill.opacity(0.15))
        .text_size(px(8.))
        .line_height(px(8.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(if cx.theme().is_dark() { dark } else { light }))
        .child(letters)
}

/// The thread list's colours for the same states (`WORKFLOW_TONE_CLASS`).
pub fn tone_color(tone: Tone, cx: &App) -> Hsla {
    let extra = theme::extra(cx);
    match tone {
        Tone::Input => extra.warning_foreground,
        Tone::Failed => cx.theme().danger,
        Tone::Working => extra.info_foreground,
        Tone::Quiet => cx.theme().muted_foreground,
        Tone::Done => extra.success_foreground,
    }
}

/// `--info` (blue-500), which no palette changes.
pub fn info() -> Hsla {
    rgb(0x2b7fff).into()
}

/// `WorkflowStateWord`.
pub fn state_word(node: &Node, cx: &App) -> Div {
    let (word, tone) = model::run_state(node);
    let color = tone_color(tone, cx);
    h_flex()
        .flex_none()
        .gap_1()
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .text_color(color)
        .when(tone == Tone::Working, |d| {
            d.child(div().size(px(6.)).rounded_full().bg(info()))
        })
        .when(tone == Tone::Done, |d| {
            d.child(lucide(Lucide::Check).size(px(12.)).text_color(color))
        })
        .child(word)
}

/// `referenceGlyph`: a reference's kind as its icon, in the ink its state has on its own page.
/// A subject says nothing of its state, so its mark wears none.
pub fn reference_mark(reference: &Reference, cx: &App) -> Icon {
    let muted = cx.theme().muted_foreground;
    let known = |color: Hsla| if reference.subject { muted } else { color };
    let (icon, color) =
        if model::reference_pull_request(&reference.kind, &reference.address).is_some() {
            match reference.state.as_deref() {
                Some("merged") => (Lucide::GitMerge, known(pages::tone(StateTone::Merged, cx))),
                Some("closed") => (
                    Lucide::GitPullRequestClosed,
                    known(pages::tone(StateTone::Closed, cx)),
                ),
                _ => (
                    Lucide::GitPullRequestArrow,
                    known(pages::tone(StateTone::Open, cx)),
                ),
            }
        } else if model::reference_issue(&reference.kind, &reference.address).is_some() {
            if reference.state.as_deref() == Some("closed") {
                (Lucide::CircleCheck, pages::tone(StateTone::Merged, cx))
            } else {
                (Lucide::CircleDot, known(pages::tone(StateTone::Open, cx)))
            }
        } else {
            (Lucide::Link, muted)
        };
    lucide(icon).size(px(12.)).flex_none().text_color(color)
}

/// `WorkflowReferenceChip`: a thing the run touched, as a chip that opens it beside the run.
pub fn reference_chip(
    id: impl Into<ElementId>,
    reference: &Reference,
    small: bool,
    open: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    let label = model::reference_label(reference);
    let title = if reference.title == label {
        String::new()
    } else {
        reference.title.clone()
    };
    let accent = theme.accent;
    h_flex()
        .id(id.into())
        .min_w_0()
        .max_w(px(288.))
        .flex_shrink_0()
        .gap(px(6.))
        .rounded_full()
        .border_1()
        .border_color(if open { theme.primary } else { theme.border })
        .when(open, |d| {
            d.shadow(vec![BoxShadow {
                color: theme.primary,
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(1.),
                inset: false,
            }])
        })
        .bg(extra.card)
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(accent))
        .map(|d| {
            if small {
                d.py(px(1.)).pl(px(6.)).pr_2().tw_2xs()
            } else {
                d.py(px(2.)).pl_2().pr(px(10.)).tw_xs()
            }
        })
        .child(reference_mark(reference, cx))
        .child(
            div()
                .flex_none()
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .when(!small && !title.is_empty(), |d| {
            d.child(div().min_w_0().truncate().child(title))
        })
}

/// `SelectTrigger size="sm"` with its list: what it shows, and the items as (value, row).
pub type Row = Rc<dyn Fn(&App) -> AnyElement>;

pub fn select(
    id: impl Into<SharedString>,
    shown: impl IntoElement,
    items: Vec<(String, Row)>,
    current: &str,
    full_width: bool,
    on_pick: impl Fn(String, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let id = id.into();
    let theme = cx.theme();
    let dark = theme.is_dark();
    let hover = if dark {
        theme.background.blend(theme.input.opacity(0.64))
    } else {
        theme.background.blend(theme.accent.opacity(0.5))
    };
    let trigger = h_flex()
        .id(SharedString::from(format!("{id}-trigger")))
        .min_h(px(28.))
        .min_w(px(144.))
        .when(full_width, |d| d.w_full())
        .justify_between()
        .gap(px(6.))
        .px(px(9.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow())
        .tw_sm()
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(div().flex_1().min_w_0().truncate().child(shown))
        .child(
            lucide(Lucide::ChevronDown)
                .size(px(14.))
                .mr(px(-4.))
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.7)),
        );
    let items = Rc::new(items);
    let (current, on_pick) = (current.to_owned(), Rc::new(on_pick));
    Popover::new(SharedString::from(format!("{id}-popover")))
        .anchor(Anchor::TopLeft)
        .appearance(false)
        .trigger(popup::trigger(trigger))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let theme = cx.theme().clone();
            popup::surface(cx)
                .min_w(px(164.))
                .p_1()
                .children(items.iter().enumerate().map(|(index, (value, row))| {
                    let (popover, on_pick, value) =
                        (popover.clone(), on_pick.clone(), value.clone());
                    popup::item(SharedString::from(format!("option-{index}")), cx)
                        .when(value == current, |d| d.bg(theme.foreground.opacity(0.08)))
                        .child(div().flex_1().min_w_0().child(row(cx)))
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            on_pick(value.clone(), window, cx);
                        })
                }))
        })
        .into_any_element()
}

/// What a clickable part of a line of text does.
pub type Link = Rc<dyn Fn(&mut Window, &mut App)>;

/// A run of text with clickable parts: each part with a handler underlines (`underline-offset-2`).
pub fn linked_text(
    id: impl Into<ElementId>,
    parts: Vec<(String, Option<Link>)>,
) -> InteractiveText {
    let mut text = String::new();
    let mut ranges = Vec::new();
    let mut handlers = Vec::new();
    for (part, handler) in parts {
        let start = text.len();
        text.push_str(&part);
        if let Some(handler) = handler {
            ranges.push(start..text.len());
            handlers.push(handler);
        }
    }
    let underline = HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        }),
        ..Default::default()
    };
    let styled = StyledText::new(text)
        .with_highlights(ranges.iter().map(|range| (range.clone(), underline)));
    InteractiveText::new(id, styled)
        .on_click(ranges, move |index, window, cx| handlers[index](window, cx))
}

/// A rich (`<T>`) message cut into [`linked_text`] parts: each top-level element in order takes
/// the next of `links`, and `{i}` reads `values[i - 1]`.
pub fn rich_links(key: &str, values: &[&str], links: Vec<Link>) -> Vec<(String, Option<Link>)> {
    let mut links = links.into_iter();
    crate::i18n::t_parts(key)
        .iter()
        .map(|part| {
            let link = matches!(part, crate::i18n::Rich::Element { .. }).then(|| links.next()).flatten();
            (rich_text(part, values), link)
        })
        .collect()
}

fn rich_text(part: &crate::i18n::Rich, values: &[&str]) -> String {
    use crate::i18n::Rich;
    match part {
        Rich::Text(text) => text.clone(),
        Rich::Value(index) => {
            let value = (*index as usize).checked_sub(1).and_then(|i| values.get(i));
            value.copied().unwrap_or_default().to_owned()
        }
        Rich::Element { children, .. } => children.iter().map(|c| rich_text(c, values)).collect(),
    }
}

/// `WorkflowsEmpty`: the workflow icon over a title and what to do, in the middle of the page.
pub fn empty(
    title: impl Into<SharedString>,
    description: Vec<(String, Option<Link>)>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let title: SharedString = title.into();
    let plain: String = description.iter().map(|(part, _)| part.as_str()).collect();
    let title_width = pages::balanced_width(&title, 20., FontWeight::SEMIBOLD, 384., window, cx);
    let width = pages::balanced_width(&plain, 14., FontWeight::NORMAL, 384., window, cx);
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            pages::empty()
                .child(pages::empty_media_icon(Lucide::Workflow, cx))
                .child(
                    v_flex()
                        .max_w(px(384.))
                        .items_center()
                        .child(
                            div()
                                .max_w(px(title_width))
                                .tw_xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .child(title),
                        )
                        .when(!plain.is_empty(), |d| {
                            d.child(
                                div()
                                    .mt_1()
                                    .max_w(px(width))
                                    .tw_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(linked_text("workflows-empty-description", description)),
                            )
                        }),
                ),
        )
        .into_any_element()
}

/// `ProblemList`: why the definitions do not load, under a bold line saying what it means.
pub fn problem_list(
    id: &str,
    title: impl Into<SharedString>,
    problems: &[Problem],
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    v_flex()
        .flex_none()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.background.blend(theme.danger.opacity(0.04)))
        .px_4()
        .py_2()
        .tw_xs()
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(extra.error_foreground)
                .child(title.into()),
        )
        .child(
            v_flex()
                .id(SharedString::from(format!("{id}-problems")))
                .mt_1()
                .max_h(px(128.))
                .overflow_y_scroll()
                .gap_1()
                .text_color(theme.muted_foreground)
                .children(problems.iter().map(|problem| {
                    let line = problem.line.map(|line| {
                        div()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.foreground)
                            .child(format!("{} ", crate::i18n::t_text("Line {1}:", &[&line.to_string()], None)))
                    });
                    div()
                        .flex()
                        .flex_wrap()
                        .children(line)
                        .child(problem.message.clone())
                })),
        )
        .into_any_element()
}

/// A muted status line (`p-6 text-sm text-muted-foreground`, `role="status"`).
pub fn status(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .p_6()
        .tw_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
        .into_any_element()
}
