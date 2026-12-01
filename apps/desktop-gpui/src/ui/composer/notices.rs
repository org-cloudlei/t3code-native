//! The notices above the composer: `ComposerBannerStack`'s `NoticeCard`s, each an attached
//! `ComposerBanner.Root` (comfortable density) joined edge to edge, the last one tucked under the
//! composer or the question drawer below it.

use crate::i18n::t;
use super::ComposerView;
use crate::theme;
use crate::ui::widgets::{Typography, icon_button, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `--chat-composer-attachment-overlap`: 1rem+1px of each card sits under what follows it.
pub(super) const OVERLAP: f32 = 17.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Variant {
    Default,
    Info,
    Warning,
    /// `errorColors`: an environment whose connection failed.
    Error,
}

/// `ComposerBannerGroup`: the machine first, then what needs you.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    Environment,
    Attention,
}

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// `ComposerBannerStackItem`.
pub(super) struct Notice {
    pub id: SharedString,
    pub variant: Variant,
    pub group: Group,
    pub icon: AnyElement,
    pub title: SharedString,
    pub description: Option<AnyElement>,
    pub actions: Vec<AnyElement>,
    pub dismiss: Option<(SharedString, Handler)>,
    pub body: Option<AnyElement>,
}

impl Notice {
    pub fn new(id: impl Into<SharedString>, icon: AnyElement, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            variant: Variant::Info,
            group: Group::Attention,
            icon,
            title: title.into(),
            description: None,
            actions: Vec::new(),
            dismiss: None,
            body: None,
        }
    }

    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    pub fn group(mut self, group: Group) -> Self {
        self.group = group;
        self
    }

    /// Plain muted text after the title (`NoticeText`, truncated).
    pub fn describe(mut self, text: impl Into<SharedString>) -> Self {
        self.description = Some(div().child(text.into()).into_any_element());
        self
    }

    pub fn description(mut self, element: AnyElement) -> Self {
        self.description = Some(element);
        self
    }

    pub fn action(mut self, element: AnyElement) -> Self {
        self.actions.push(element);
        self
    }

    pub fn dismiss(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.dismiss = Some((label.into(), Box::new(handler)));
        self
    }

    pub fn body(mut self, element: AnyElement) -> Self {
        self.body = Some(element);
        self
    }

    /// Only the machine's own trouble stays beside an open question (`shelfItems`).
    pub fn survives_question(&self) -> bool {
        self.id.as_ref() == HELD_SEND
            || (self.group == Group::Environment
                && matches!(self.variant, Variant::Warning | Variant::Error))
    }
}

/// `HELD_COMPOSER_SEND_BANNER_ID`.
pub(super) const HELD_SEND: &str = "held-composer-send";

/// A notice's 12px glyph in the icon column.
pub(super) fn glyph(icon: Lucide, cx: &App) -> AnyElement {
    lucide(icon)
        .size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .into_any_element()
}

/// `Spinner`: a turning `LoaderCircle`, only while a send is held.
pub(super) fn spinner(size: f32, cx: &App) -> AnyElement {
    lucide(Lucide::LoaderCircle)
        .size(px(size))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
        .with_animation(
            "spinner",
            Animation::new(std::time::Duration::from_secs(1)).repeat(),
            |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}

/// `Button size="xs" variant="ghost"`.
pub(super) fn ghost_xs(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    h_flex()
        .id(id.into())
        .flex_none()
        .h_6()
        .px_2()
        .gap_1p5()
        .rounded(px(8.))
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |b| b.bg(accent))
        .child(label.into())
}

/// A card's outline and its tint over the composer glass (`variantColors`).
fn colors(variant: Variant, cx: &App) -> (Hsla, Option<Hsla>) {
    let extra = theme::extra(cx);
    match variant {
        Variant::Warning => (extra.warning.opacity(0.28), Some(extra.warning.opacity(0.08))),
        Variant::Error => {
            let error = cx.theme().danger;
            (error.opacity(0.32), Some(error.opacity(0.08)))
        }
        Variant::Default | Variant::Info => (extra.composer_outline, None),
    }
}

/// The `ComposerBanner.Root` surface of one card in a stack. `first` rounds and borders its top;
/// `last` tucks its bottom under what follows instead of handing off to the next card.
pub(super) fn surface(variant: Variant, first: bool, last: bool, cx: &App) -> Div {
    let (outline, tint) = colors(variant, cx);
    let dark = cx.theme().is_dark();
    v_flex()
        // `px-1` from the surface's edge, whose outline the web draws over the padding.
        .px(px(3.))
        .border_l_1()
        .border_r_1()
        .border_color(outline)
        .tw_xs()
        .map(|s| super::super::popup::composer_glass(s, cx))
        .when_some(tint, |s, tint| s.bg(theme::extra(cx).composer.blend(tint)))
        .map(|s| {
            if first {
                s.rounded_t(px(16.)).border_t_1().pt(px(4.))
            } else {
                s.pt(px(5.))
            }
        })
        .map(|s| {
            if last {
                s.border_b_1().pb(px(4. + OVERLAP))
            } else {
                s.pb(px(5.))
            }
        })
        .when(first && !dark, |s| s.shadow_xs())
}

fn card(notice: Notice, first: bool, last: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let id = notice.id.clone();
    let has_actions = !notice.actions.is_empty() || notice.dismiss.is_some();
    let title = notice.title.clone();
    let row = h_flex()
        .w_full()
        .min_h_6()
        .gap_1()
        .child(
            h_flex()
                .size_6()
                .flex_none()
                .justify_center()
                .child(notice.icon),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .line_height(px(24.))
                        .child(title),
                )
                .children(notice.description.map(|description| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(description)
                })),
        )
        .when(has_actions, |row| {
            row.child(
                h_flex()
                    .flex_none()
                    .min_w(px(48.))
                    .gap_1()
                    .justify_end()
                    .children(notice.actions)
                    .children(notice.dismiss.map(|(label, handler)| {
                        icon_button(
                            SharedString::from(format!("notice-{id}-dismiss")),
                            Lucide::X,
                            24.,
                            14.,
                            cx,
                        )
                        .tooltip(tip(label))
                        .on_click(move |event, window, cx| handler(event, window, cx))
                        .into_any_element()
                    })),
            )
        });
    surface(notice.variant, first, last, cx)
        .child(row)
        .children(notice.body)
        .into_any_element()
}

/// `ComposerBannerStack`: grouped, then each card joined to the next. `more_below` says a drawer
/// (the open question) follows, so the last card hands off to it instead of the composer.
pub(super) fn stack(mut notices: Vec<Notice>, more_below: bool, cx: &App) -> Vec<AnyElement> {
    notices.sort_by_key(|n| n.group);
    let count = notices.len();
    notices
        .into_iter()
        .enumerate()
        .map(|(index, notice)| card(notice, index == 0, index + 1 == count && !more_below, cx))
        .collect()
}

/// `ComposerBanner.Body` inside `ComposerBanner.Scroll`: content aligned past the icon column.
pub(super) fn body(content: impl IntoElement) -> Div {
    v_flex().min_w_0().pl(px(28.)).child(content)
}

impl ComposerView {
    /// `heldComposerSendBannerItem`, while a send waits for its uploads.
    pub(super) fn held_send_notice(&self, cx: &mut Context<Self>) -> Option<Notice> {
        let held = self
            .send_held
            .as_ref()
            .is_some_and(|(key, _)| *key == self.route_key);
        if !held {
            return None;
        }
        Some(
            Notice::new(
                HELD_SEND,
                spinner(12., cx),
                t("Sending message"),
            )
            .describe(t("Edit or press Esc to cancel"))
            .action(
                ghost_xs("held-send-cancel", t("Cancel"), cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.send_held = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
        )
    }

    /// `freshSessionBannerItem`, while `/clear` is armed for this thread. An approval's feedback
    /// goes to that approval, so the armed session waits for the next message.
    pub(super) fn fresh_session_notice(&self, cx: &mut Context<Self>) -> Option<Notice> {
        let thread_id = self.fresh_session_armed(cx)?;
        if self.approval(cx).is_some() {
            return None;
        }
        Some(
            Notice::new("fresh-session", glyph(Lucide::Eraser, cx), t("Your next message starts a fresh session"))
                .describe(t("The agent won't see earlier messages in this thread."))
                .dismiss(
                    t("Keep the current session"),
                    cx.listener(move |this, _, _, cx| {
                        this.fresh_sessions.remove(&thread_id);
                        cx.notify();
                    }),
                ),
        )
    }
}
