//! The small pieces every pull request and issue surface draws alike:
//! `pullRequestPresentation.tsx` (state, check and review glyphs, the actor label, the diff stat,
//! the meta line), `pullRequestIcons.tsx`, and the `ui/button.tsx` and `ui/badge.tsx` sizes the
//! detail panels use.

use crate::model::change_request::{Actor, Check, Outcome};
use crate::ui::dialog::{self, Variant};
use crate::ui::pages::{Tone, tone};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `PULL_REQUEST_STATE_PRESENTATION`'s glyph and tone for `open`, `draft`, `closed` or `merged`.
pub fn state_glyph(key: &str, cx: &App) -> (Icon, Hsla) {
    match key {
        "open" => (lucide(Lucide::GitPullRequestArrow), tone(Tone::Open, cx)),
        "draft" => (lucide(Lucide::GitPullRequestDraft), tone(Tone::Draft, cx)),
        "merged" => (lucide(Lucide::GitMerge), tone(Tone::Merged, cx)),
        _ => (lucide(Lucide::GitPullRequestClosed), tone(Tone::Closed, cx)),
    }
}

/// `text-emerald-600 dark:text-emerald-300/90`.
pub fn success(cx: &App) -> Hsla {
    tone(Tone::Open, cx)
}

pub fn destructive(cx: &App) -> Hsla {
    tone(Tone::Destructive, cx)
}

/// `text-muted-foreground/70`.
fn faint(cx: &App) -> Hsla {
    cx.theme().muted_foreground.opacity(0.7)
}

/// `CHECK_STATUS_PRESENTATION`: the 14px status glyph. Running checks show the spinner's ring,
/// still: nothing in a panel animates.
pub fn check_icon(status: &str, cx: &App) -> Icon {
    let (icon, color) = match status {
        "pending" => (Lucide::LoaderCircle, rgb_or(0xfe9a00, cx)),
        "action-required" => (Lucide::CircleDot, tone(Tone::Amber, cx)),
        "success" => (Lucide::CircleCheck, success(cx)),
        "failure" => (Lucide::CircleX, destructive(cx)),
        "cancelled" => (Lucide::OctagonX, faint(cx)),
        "skipped" => (Lucide::CircleSlash, faint(cx)),
        _ => (Lucide::CircleDashed, faint(cx)),
    };
    lucide(icon).size(px(14.)).flex_none().text_color(color)
}

/// `text-amber-500`, the same in both modes.
fn rgb_or(hex: u32, _: &App) -> Hsla {
    rgb(hex).into()
}

/// `CHECKS_STATE_PRESENTATION`.
pub fn checks_state_icon(state: &str, size: f32, cx: &App) -> Icon {
    let (icon, color) = match state {
        "passing" => (Lucide::CircleCheck, success(cx)),
        "failing" => (Lucide::CircleX, destructive(cx)),
        _ => (Lucide::CircleDot, tone(Tone::Amber, cx)),
    };
    lucide(icon).size(px(size)).flex_none().text_color(color)
}

/// `REVIEW_OUTCOME_PRESENTATION`'s tone.
pub fn outcome_tone(outcome: Outcome, cx: &App) -> Hsla {
    match outcome {
        Outcome::Approved => success(cx),
        Outcome::ChangesRequested => destructive(cx),
        Outcome::Dismissed => faint(cx),
    }
}

pub fn outcome_icon(outcome: Outcome) -> Lucide {
    match outcome {
        Outcome::Approved => Lucide::CircleCheck,
        Outcome::ChangesRequested => Lucide::CircleX,
        Outcome::Dismissed => Lucide::CircleDashed,
    }
}

/// `PullRequestReviewOutcomeBadge` (`Badge size="sm"`, success, error or outline).
pub fn outcome_badge(outcome: Outcome, cx: &App) -> Div {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let dark = theme.is_dark();
    let (bg, fg, border) = match outcome {
        Outcome::Approved => (
            extra.success_foreground.opacity(if dark { 0.16 } else { 0.08 }),
            extra.success_foreground,
            transparent_black(),
        ),
        Outcome::ChangesRequested => (
            extra.error_foreground.opacity(if dark { 0.16 } else { 0.08 }),
            extra.error_foreground,
            transparent_black(),
        ),
        Outcome::Dismissed => (theme.background, theme.foreground, theme.input),
    };
    h_flex()
        .flex_none()
        .h(px(16.))
        .px(px(3.))
        .gap_1()
        .rounded(px(4.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_size(px(10.))
        .line_height(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(lucide(outcome_icon(outcome)).size(px(12.)))
        .child(outcome.label())
}

/// `Badge size="control" variant="outline"`: the header's Private and Merged/Closed marks.
pub fn control_badge(cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_none()
        .h(px(24.))
        .min_w(px(24.))
        .px(px(7.))
        .gap_1()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(if theme.is_dark() {
            dialog::control_fill(cx)
        } else {
            theme.background
        })
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
}

/// `Button size="xs"`: 24px tall, a 14px icon, `text-xs`.
pub fn xs_button(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let label: SharedString = label.into();
    let icon_color = match variant {
        Variant::Primary => theme.primary_foreground,
        Variant::DestructiveOutline => theme.danger,
        Variant::Outline | Variant::Ghost => theme.muted_foreground,
        _ => theme.muted_foreground,
    };
    dialog::button_with(id, None, "", variant, enabled, cx)
        .h(px(24.))
        .px(px(7.))
        .gap(px(6.))
        .tw_xs()
        .children(icon.map(|icon| {
            lucide(icon)
                .size(px(14.))
                .mx(px(-2.))
                .text_color(if variant == Variant::GhostMuted {
                    theme.muted_foreground
                } else {
                    icon_color
                })
        }))
        .when(!label.is_empty(), |b| b.child(label))
}

/// `Button size="icon-xs"`: a 24px square around a 14px glyph.
pub fn icon_xs(id: impl Into<ElementId>, icon: Lucide, variant: Variant, cx: &App) -> Stateful<Div> {
    let color = cx.theme().muted_foreground;
    dialog::button_with(id, None, "", variant, true, cx)
        .size(px(24.))
        .px_0()
        .child(lucide(icon).size(px(14.)).text_color(color))
}

/// `Button size="sm"` (28px).
pub fn sm_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    dialog::button_with(id, None, label, variant, enabled, cx)
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
}

/// `PullRequestMetaLine`: segments split by a faint middle dot.
pub fn meta_line(segments: Vec<AnyElement>, cx: &App) -> Div {
    let dot = cx.theme().muted_foreground.opacity(0.5);
    let mut line = h_flex().min_w_0().gap(px(6.));
    for (index, segment) in segments.into_iter().enumerate() {
        if index > 0 {
            line = line.child(div().flex_none().text_color(dot).child("·"));
        }
        line = line.child(segment);
    }
    line
}

/// `PullRequestDiffStat`: `+12 -3`, nothing for an empty change.
pub fn diff_stat(additions: u64, deletions: u64, cx: &App) -> Option<Div> {
    if additions == 0 && deletions == 0 {
        return None;
    }
    let extra = crate::theme::extra(cx);
    let count = crate::model::usage::format_count;
    Some(
        h_flex()
            .flex_none()
            .gap_1()
            .font_family(cx.theme().mono_font_family.clone())
            .child(
                div()
                    .text_color(extra.success_foreground)
                    .child(format!("+{}", count(additions as f64))),
            )
            .child(
                div()
                    .text_color(extra.error_foreground)
                    .child(format!("-{}", count(deletions as f64))),
            ),
    )
}

/// `PullRequestActorLabel`: the avatar and login (`variant="label"`), its name and profile in
/// the tooltip; a click opens the profile where the host has one.
pub fn actor_label(
    id: impl Into<SharedString>,
    actor: Option<&Actor>,
    profile: Option<String>,
    avatar_only: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let login = actor.map_or("ghost", |a| a.login.as_str()).to_owned();
    let named = actor.map_or_else(|| login.clone(), Actor::named);
    let tooltip = match &profile {
        Some(_) => format!("{named} · Open profile"),
        None => named,
    };
    let foreground = cx.theme().foreground;
    let avatar = crate::ui::avatar::avatar(
        &login,
        actor.and_then(|a| a.avatar_url.as_deref()),
        16.,
        window,
        cx,
    );
    h_flex()
        .id(ElementId::Name(id.into()))
        .min_w_0()
        .flex_shrink(1.)
        .gap(px(6.))
        .child(avatar)
        .when(!avatar_only, |d| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(foreground)
                    .child(login),
            )
        })
        .tooltip(crate::ui::widgets::tip(tooltip))
        .when_some(profile, |d, url| {
            d.cursor_pointer().on_click(move |_, _, cx| cx.open_url(&url))
        })
}

/// `PullRequestCheckStatusIcon` for the check's label column.
pub fn check_row_label(check: &Check) -> &'static str {
    crate::model::change_request::check_status_label(check)
}

/// `rounded-md` hover row in a menu panel: 28px, icon slot, label.
pub fn menu_row(
    id: impl Into<ElementId>,
    icon: Option<AnyElement>,
    label: impl Into<SharedString>,
    destructive: bool,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let danger = theme.danger;
    crate::ui::pages::item(id, false, enabled, cx)
        .when(destructive, |d| d.text_color(danger))
        .when_some(icon, |d, icon| d.child(div().w(px(14.)).flex_none().child(icon)))
        .child(div().min_w_0().flex_1().truncate().child(label.into()))
}

/// The label for an opaque reaction content (`REACTION_EMOJI`).
pub fn reaction_emoji(content: &str) -> &'static str {
    match content {
        "thumbs-up" => "👍",
        "thumbs-down" => "👎",
        "laugh" => "😄",
        "hooray" => "🎉",
        "confused" => "😕",
        "heart" => "❤️",
        "rocket" => "🚀",
        _ => "👀",
    }
}

/// `PullRequestReactionBar` read-only: each reaction's emoji and count, the viewer's own
/// highlighted.
pub fn reactions(reactions: &[crate::model::change_request::Reaction], cx: &App) -> Option<Div> {
    if reactions.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let info = crate::theme::extra(cx).info_foreground;
    Some(
        h_flex()
            .ml_auto()
            .flex_none()
            .gap_1()
            .children(reactions.iter().map(|reaction| {
                h_flex()
                    .h(px(20.))
                    .px(px(6.))
                    .gap_1()
                    .rounded_full()
                    .border_1()
                    .border_color(if reaction.viewer_has_reacted {
                        info.opacity(0.4)
                    } else {
                        theme.border
                    })
                    .when(reaction.viewer_has_reacted, |d| d.bg(info.opacity(0.08)))
                    .tw_2xs()
                    .text_color(theme.muted_foreground)
                    .child(reaction_emoji(&reaction.content))
                    .child(reaction.count.to_string())
            })),
    )
}

/// `api.dialogs.confirm`: the question in an alert dialog over the window.
pub fn open_confirm(confirm: dialog::Confirm, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ConfirmView {
        confirm,
        focus: cx.focus_handle(),
    });
    let focus = view.read(cx).focus.clone();
    crate::ui::details::overlay::open(view.into(), &focus, window, cx);
}

struct ConfirmView {
    confirm: dialog::Confirm,
    focus: FocusHandle,
}

impl Render for ConfirmView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dialog::confirm(&self.confirm, &self.focus, crate::ui::details::overlay::close, cx)
    }
}
