//! SSH password and verification prompts (`SshPasswordPromptDialog.tsx`): an SSH login that keys
//! and the agent could not finish asks here, over everything else, one prompt at a time.

use crate::environment::ssh::{self, PasswordRequest};
use crate::i18n::{Rich, t, t_parts};
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::kit;
use crate::ui::widgets::Typography;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::VecDeque;
use std::time::Duration;

/// Above the dialog it may interrupt (10), below toasts (50).
const PROMPT_PRIORITY: usize = 11;
const EXPIRED: &str = "This SSH verification prompt expired. Try connecting again.";

struct Layer {
    host: Entity<Host>,
}

impl Global for Layer {}

/// The prompts waiting for an answer, the first one shown.
pub struct Host {
    queue: VecDeque<PasswordRequest>,
    input: Option<Entity<InputState>>,
    error: Option<String>,
    now_ms: i64,
    ticking: bool,
    _subscription: Option<Subscription>,
}

/// Listens for prompts for the life of the window, so one that arrives while no settings page is
/// open still waits for an answer.
pub fn init(window: &mut Window, cx: &mut App) {
    if cx.has_global::<Layer>() {
        return;
    }
    let host = cx.new(|_| Host {
        queue: VecDeque::new(),
        input: None,
        error: None,
        now_ms: 0,
        ticking: false,
        _subscription: None,
    });
    cx.set_global(Layer { host: host.clone() });
    let prompts = ssh::PROMPTS.1.clone();
    window
        .spawn(cx, async move |cx| {
            while let Ok(request) = prompts.recv().await {
                let _ = cx.update(|window, cx| {
                    host.update(cx, |host, cx| {
                        host.queue.push_back(request);
                        if host.queue.len() == 1 {
                            host.show(window, cx);
                        }
                    })
                });
            }
        })
        .detach();
}

pub fn views(cx: &App) -> Vec<AnyView> {
    cx.try_global::<Layer>()
        .map(|layer| vec![layer.host.clone().into()])
        .unwrap_or_default()
}

/// `describeSshTarget`.
fn describe(request: &PasswordRequest) -> String {
    match &request.username {
        Some(user) if !user.is_empty() => format!("{user}@{}", request.destination),
        _ => request.destination.clone(),
    }
}

/// `formatRemainingSeconds`.
fn remaining_label(seconds: i64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Host {
    fn expired(&self) -> bool {
        self.queue.front().is_some_and(|r| self.now_ms >= r.expires_at_ms)
    }

    /// A fresh, focused field for the first prompt in the queue.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.now_ms = crate::auth::now_ms() as i64;
        if self.queue.is_empty() {
            self.input = None;
            self._subscription = None;
            cx.notify();
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        self._subscription = Some(cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit(window, cx);
            }
        }));
        input.update(cx, |state, cx| state.focus(window, cx));
        self.input = Some(input);
        self.tick(window, cx);
        cx.notify();
    }

    /// The countdown, once a second while a prompt is up. A prompt its connection stopped
    /// waiting for (`onSshPasswordPromptSettled`) leaves on the next tick.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this
                    .update_in(cx, |this, window, cx| {
                        this.now_ms = crate::auth::now_ms() as i64;
                        let expired = this.expired();
                        if !expired && this.queue.front().is_some_and(|r| r.reply.is_closed()) {
                            this.queue.pop_front();
                            this.show(window, cx);
                        }
                        if this.expired()
                            && let Some(input) = &this.input
                        {
                            input.update(cx, |state, cx| state.set_disabled(true, cx));
                        }
                        cx.notify();
                        let keep = !this.queue.is_empty() && !this.expired();
                        this.ticking = keep;
                        keep
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.queue.front() else { return };
        if self.expired() {
            self.error = Some(EXPIRED.into());
            cx.notify();
            return;
        }
        let password = self.input.as_ref().map(|i| i.read(cx).value().to_string()).unwrap_or_default();
        if request.reply.try_send(Some(password)).is_err() {
            self.error = Some(EXPIRED.into());
            cx.notify();
            return;
        }
        self.queue.pop_front();
        self.show(window, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.queue.pop_front() else { return };
        let _ = request.reply.try_send(None);
        self.show(window, cx);
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(request), Some(input)) = (self.queue.front(), self.input.clone()) else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let expired = self.expired();
        let target = describe(request);
        let run = |len: usize, family: SharedString| TextRun {
            len,
            font: font(family),
            color: theme.muted_foreground,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // The target is the message's `<code>`, in the mono font wherever the language puts it.
        let (mut text, mut runs) = (String::new(), Vec::new());
        for part in t_parts(
            "Enter the password or verification code required by <code>{2}</code>. T3 Code passes your response to the local SSH process and keeps it in memory to reuse for this host. T3 Code does not write it to disk.",
        ) {
            let (piece, family) = match part {
                Rich::Text(piece) => (piece, theme.font_family.clone()),
                _ => (target.clone(), theme.mono_font_family.clone()),
            };
            runs.push(run(piece.len(), family));
            text.push_str(&piece);
        }
        let description = StyledText::new(text).with_runs(runs);
        let seconds = ((request.expires_at_ms - self.now_ms).max(0) + 999) / 1000;
        let countdown = if expired {
            div()
                .flex_none()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.danger)
                .child(t("Expired"))
        } else {
            div()
                .flex_none()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(remaining_label(seconds))
        };
        let expired_note = || t("This SSH verification prompt expired. Try connecting again.");
        let note = match (expired, &self.error) {
            (true, _) => Some(expired_note()),
            (false, Some(error)) if error == EXPIRED => Some(expired_note()),
            (false, error) => error.clone(),
        };
        let note = match note {
            Some(error) => div().tw_sm().text_color(theme.danger).child(error),
            None => div()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(t_jsx("SSH keys may replace a password, but your server can still require a verification code.")),
        };
        let field = kit::input_field(&input, 396., false, cx)
            .w_full()
            .when(expired, |d| d.opacity(0.64));
        let overlay = dialog::overlay("ssh-password-prompt", cx)
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                cx.stop_propagation();
                this.cancel(window, cx);
            }))
            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
            .child(
                dialog::popup("ssh-password-prompt-popup", 448., cx)
                    .child(
                        dialog::header(t_jsx("SSH verification required"), None, cx)
                            .child(div().tw_sm().child(description)),
                    )
                    .child(
                        v_flex()
                            .gap_3()
                            .px_6()
                            .pt_1()
                            .pb_6()
                            .child(
                                v_flex()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .tw_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.foreground)
                                                    .child(request.prompt.clone()),
                                            )
                                            .child(countdown),
                                    )
                                    .child(field),
                            )
                            .child(note),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button(
                                    "ssh-password-cancel",
                                    None,
                                    if expired { t("Dismiss") } else { t("Cancel") },
                                    Variant::Outline,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                            )
                            .child(
                                dialog::button_with(
                                    "ssh-password-continue",
                                    None,
                                    t_jsx("Continue"),

                                    Variant::Primary,
                                    !expired,
                                    cx,
                                )
                                .when(!expired, |b| {
                                    b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                                }),
                            ),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .child(deferred(div().absolute().inset_0().child(overlay)).with_priority(PROMPT_PRIORITY))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{describe, remaining_label};
    use crate::environment::ssh::PasswordRequest;

    #[test]
    fn the_target_and_countdown_read_as_on_the_web() {
        let (reply, _answer) = async_channel::bounded(1);
        let mut request = PasswordRequest {
            destination: "devbox".into(),
            username: Some("root".into()),
            prompt: "Password:".into(),
            expires_at_ms: 0,
            reply,
        };
        assert_eq!(describe(&request), "root@devbox");
        request.username = None;
        assert_eq!(describe(&request), "devbox");
        assert_eq!(remaining_label(180), "3:00");
        assert_eq!(remaining_label(65), "1:05");
    }
}
