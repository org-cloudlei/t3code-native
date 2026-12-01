//! `McpSignInAction.tsx`: "Sign in" on a notice that says an MCP server needs it. The user
//! approves in a browser, then pastes back the address the browser landed on.

use super::plan::input_frame;
use super::{Ctx, Size, Tone, button, inline_button};
use crate::state::Toast;
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// What the notice names: the thread, its provider thread and the server.
#[derive(Clone)]
pub struct SignIn {
    pub thread_id: String,
    pub provider_thread_id: String,
    pub server: String,
    pub notice_ms: i64,
}

impl SignIn {
    pub fn from_item(item: &crate::model::thread::TurnItem) -> Option<Self> {
        Some(Self {
            thread_id: item.str("threadId")?.to_owned(),
            provider_thread_id: item.str("providerThreadId")?.to_owned(),
            server: item.raw.pointer("/mcpSignIn/server")?.as_str()?.to_owned(),
            notice_ms: item.updated_ms().unwrap_or(0),
        })
    }

    fn key(&self) -> (String, String, i64) {
        (self.thread_id.clone(), self.server.clone(), self.notice_ms)
    }

    fn input(&self) -> Value {
        json!({"threadId": self.thread_id, "providerThreadId": self.provider_thread_id, "server": self.server})
    }
}

/// The notice row's trailing "Sign in", or "Signed in" once it is.
pub fn action(ctx: &Ctx, sign_in: &SignIn, cx: &App) -> AnyElement {
    if ctx.cards.read(cx).mcp_signed_in.contains(&sign_in.key()) {
        return div()
            .flex_none()
            .tw_sm()
            .text_color(crate::theme::extra(cx).success_foreground)
            .child(t_jsx("Signed in"))
            .into_any_element();
    }
    let (ctx, sign_in) = (ctx.clone(), sign_in.clone());
    inline_button(
        SharedString::from(format!("mcp-sign-in-{}", sign_in.server)),
        t_jsx("Sign in"),
        Tone::Default,
        true,
        cx,
    )
    .tw_sm()
    .on_click(move |_, window, cx| {
        cx.stop_propagation();
        let dialog = cx.new(|cx| SignInDialog::new(ctx.clone(), sign_in.clone(), window, cx));
        let focus = dialog.read(cx).focus.clone();
        dialog.update(cx, |dialog, cx| dialog.begin(window, cx));
        crate::ui::details::overlay::open(dialog.into(), &focus, window, cx);
    })
    .into_any_element()
}

enum Phase {
    Starting,
    Ready(String),
    Finishing(String),
    Failed(Option<String>, String),
}

struct SignInDialog {
    ctx: Ctx,
    sign_in: SignIn,
    focus: FocusHandle,
    phase: Phase,
    callback: Entity<InputState>,
    copied: bool,
    /// Counts attempts, so a result after a close or a restart changes nothing.
    attempt: u64,
    _subscription: Subscription,
}

impl SignInDialog {
    fn new(ctx: Ctx, sign_in: SignIn, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let callback = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(&callback, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.finish(window, cx);
            } else if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            ctx,
            sign_in,
            focus: cx.focus_handle(),
            phase: Phase::Starting,
            callback,
            copied: false,
            attempt: 0,
            _subscription: subscription,
        }
    }

    fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.attempt += 1;
        let key = self.sign_in.key();
        self.ctx.cards.update(cx, |cards, cx| {
            cards.mcp_signed_in.insert(key);
            cx.notify();
        });
        crate::ui::details::overlay::close(window, cx);
        self.ctx.stores.show_toast(
            Toast::success(crate::i18n::t_with("Signed in to {server}", &[("server", &self.sign_in.server)])),
            cx,
        );
    }

    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.attempt += 1;
        let attempt = self.attempt;
        self.phase = Phase::Starting;
        self.callback.update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
        let reply = self
            .ctx
            .stores
            .client
            .call_with_reply("provider.mcpSignIn.start", self.sign_in.input());
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                if attempt != this.attempt {
                    return;
                }
                match result {
                    Ok(Ok(value)) => match value.get("authorizationUrl").and_then(Value::as_str) {
                        Some(url) => this.phase = Phase::Ready(url.to_owned()),
                        None => return this.done(window, cx),
                    },
                    Ok(Err(error)) => {
                        this.phase = Phase::Failed(None, crate::model::vcs::error_message(&error))
                    }
                    Err(_) => this.phase = Phase::Failed(None, "The connection closed.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = match &self.phase {
            Phase::Ready(url) => url.clone(),
            Phase::Failed(Some(url), _) => url.clone(),
            _ => return,
        };
        let callback = self.callback.read(cx).value().trim().to_owned();
        if callback.is_empty() {
            return;
        }
        let attempt = self.attempt;
        self.phase = Phase::Finishing(url.clone());
        cx.notify();
        let mut input = self.sign_in.input();
        input["callbackUrl"] = json!(callback);
        let reply = self
            .ctx
            .stores
            .client
            .call_with_reply("provider.mcpSignIn.complete", input);
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                if attempt != this.attempt {
                    return;
                }
                match result {
                    Ok(Ok(_)) => return this.done(window, cx),
                    Ok(Err(error)) => {
                        this.phase = Phase::Failed(Some(url), crate::model::vcs::error_message(&error))
                    }
                    Err(_) => this.phase = Phase::Failed(Some(url), "The connection closed.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SignInDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let url = match &self.phase {
            Phase::Ready(url) | Phase::Finishing(url) | Phase::Failed(Some(url), _) => Some(url.clone()),
            _ => None,
        };
        let finishing = matches!(self.phase, Phase::Finishing(_));
        let failed = match &self.phase {
            Phase::Failed(_, message) => Some(message.clone()),
            _ => None,
        };
        let close = |window: &mut Window, cx: &mut App| crate::ui::details::overlay::close(window, cx);
        let mut panel = v_flex().px_6().pt_1().pb_1().gap_4();
        if matches!(self.phase, Phase::Starting) {
            panel = panel.child(
                div()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(t_jsx("Starting the sign-in…")),
            );
        }
        if let Some(url) = url.clone() {
            let copy_url = url.clone();
            panel = panel
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            button("mcp-open", Some(Lucide::ExternalLink), t_jsx("Open sign-in page"), Variant::Outline, Size::Sm, true, cx)
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                        .child(
                            button(
                                "mcp-copy",
                                Some(if self.copied { Lucide::Check } else { Lucide::Copy }),
                                t_jsx("Copy link"),
                                Variant::Ghost,
                                Size::Sm,
                                true,
                                cx,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                                this.copied = true;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    v_flex()
                        .gap(px(6.))
                        .tw_sm()
                        .child(t_jsx("Address of the page your browser opened"))
                        .child(input_frame(&self.callback, cx)),
                );
        }
        if let Some(message) = failed.clone() {
            panel = panel.child(
                div()
                    .mt_3()
                    .tw_sm()
                    .text_color(crate::theme::extra(cx).error_foreground)
                    .child(message),
            );
        }
        let can_finish = url.is_some() && !finishing && !self.callback.read(cx).value().trim().is_empty();
        let footer = h_flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .px_6()
            .py_4()
            .child(dialog::button("mcp-cancel", None, t_jsx("Cancel"), Variant::Outline, cx).on_click(move |_, window, cx| close(window, cx)))
            .child(if url.is_none() && failed.is_some() {
                dialog::button("mcp-retry", None, t_jsx("Try again"), Variant::Primary, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.begin(window, cx)))
            } else {
                dialog::button_with("mcp-finish", None, t_jsx("Finish sign-in"), Variant::Primary, can_finish, cx)
                    .when(can_finish, |b| b.on_click(cx.listener(|this, _, window, cx| this.finish(window, cx))))
            });
        let server = self.sign_in.server.clone();
        dialog::overlay("mcp-sign-in", cx)
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close(window, cx);
                }
            })
            .on_click(move |_, window, cx| close(window, cx))
            .child(
                dialog::popup("mcp-sign-in-popup", 512., cx)
                    .child(dialog::header(
                        crate::i18n::t_with("Sign in to {server}", &[("server", &server)]),
                        Some(t_jsx("Approve access in your browser. It then opens a page that may not load: copy that page's address and paste it here.").into()),
                        cx,
                    ))
                    .child(panel)
                    .child(footer),
            )
    }
}
