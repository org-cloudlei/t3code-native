//! `LinkRequestCard.tsx`: an agent asks to link another environment. Decline answers at once;
//! "Review link…" opens the dialog that picks the machine, pairing code and access.

use super::plan::input_frame;
use super::{Ctx, Size, button, card, error_line, row_icon, work_log_row};
use crate::i18n::{t, t_with};
use crate::model::requests::{self, Display, LinkAnswer, Outcome};
use crate::model::thread::TurnItem;
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct LinkState {
    pub declining: bool,
    pub error: Option<String>,
}

const GENERIC: &str = "Could not answer the request. Try again.";
const TAGS: &[&str] = &["PeerLinkRequestError", "PeerPairingCodeError"];

/// Whether the agent left the machine for the user to pick.
fn picks_machine(item: &TurnItem) -> bool {
    item.str("environmentId").is_none() && item.str("url").is_none()
}

pub fn render(ctx: &Ctx, item: &TurnItem, cx: &mut App) -> AnyElement {
    let display = requests::link_display(item);
    match &display {
        Display::Pending => {}
        Display::Elsewhere(label) | Display::Answered { label, .. } => {
            let icon = match &display {
                Display::Elsewhere(_) => Lucide::Link,
                Display::Answered { outcome: Outcome::Done, .. } => Lucide::Check,
                Display::Answered { outcome: Outcome::Failed, .. } => Lucide::X,
                _ => Lucide::Minus,
            };
            return work_log_row(row_icon(icon, cx), label.clone(), None, false, cx)
                .into_any_element();
        }
    }
    let theme = cx.theme().clone();
    let state = ctx.cards.read(cx).links.get(&item.id);
    let declining = state.is_some_and(|s| s.declining);
    let error = state.and_then(|s| s.error.clone());
    let title = if item.str("url").is_none() {
        t("Link a machine to this environment")
    } else {
        t_with("Link {target} to this environment", &[("target", &requests::link_target_name(item))])
    };
    let reason = item.str("reason").unwrap_or("").trim().to_owned();
    let decline = {
        let (ctx, item) = (ctx.clone(), item.clone());
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let Some(payload) = requests::link_answer(&item, LinkAnswer::Decline) else {
                return;
            };
            let key = item.id.clone();
            ctx.cards.update(cx, |cards, cx| {
                let state = cards.links.entry(key.clone()).or_default();
                state.declining = true;
                state.error = None;
                cx.notify();
            });
            super::call(&ctx.stores, &ctx.cards, "peerLinks.answerRequest", payload, move |cards, result, _| {
                let state = cards.links.entry(key).or_default();
                state.declining = false;
                if let Err(error) = result {
                    state.error = Some(requests::failure_message(&error, TAGS, &t(GENERIC)));
                }
            }, cx);
        }
    };
    let review = {
        let (ctx, item) = (ctx.clone(), item.clone());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let dialog = cx.new(|cx| LinkDialog::new(ctx.clone(), item.clone(), window, cx));
            let focus = dialog.read(cx).focus.clone();
            crate::ui::details::overlay::open(dialog.into(), &focus, window, cx);
        }
    };
    card(cx)
        .child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(title),
                )
                .when(!reason.is_empty(), |d| {
                    d.child(div().tw_sm().text_color(theme.muted_foreground).child(reason))
                }),
        )
        .children(error.map(|e| error_line(e, cx)))
        .child(
            h_flex()
                .min_w_0()
                .justify_end()
                .gap_2()
                .child(
                    button(
                        SharedString::from(format!("link-decline-{}", item.id)),
                        None,
                        t_jsx("Decline"),
                        Variant::GhostMuted,
                        Size::Xs,
                        !declining,
                        cx,
                    )
                    .when(!declining, |b| b.on_click(decline)),
                )
                .child(
                    button(
                        SharedString::from(format!("link-review-{}", item.id)),
                        None,
                        if picks_machine(item) { t("Choose machine…") } else { t("Review link…") },
                        Variant::Primary,
                        Size::Xs,
                        !declining,
                        cx,
                    )
                    .when(!declining, |b| b.on_click(review)),
                ),
        )
        .into_any_element()
}

/// A machine this environment links to already (`peerLinks.list`), which the agent can use as
/// it is.
#[derive(Clone)]
struct Linked {
    environment_id: String,
    label: String,
}

/// `LinkRequestDialog`. This client knows only its own server, so the machines it offers are
/// the ones this environment already links to, and an address with a pairing code.
struct LinkDialog {
    ctx: Ctx,
    item: TurnItem,
    focus: FocusHandle,
    linked: Option<Vec<Linked>>,
    /// The machine picked; `None` is "Another address…".
    choice: Option<String>,
    address: Entity<InputState>,
    code: Entity<InputState>,
    access: String,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl LinkDialog {
    fn new(ctx: Ctx, item: TurnItem, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://machine.tailnet.ts.net")
                .default_value(item.str("url").unwrap_or("").to_owned())
        });
        let code = cx.new(|cx| InputState::new(window, cx).placeholder(t("Paste the code")));
        let subscriptions = [&address, &code]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        this.error = None;
                        cx.notify()
                    }
                    _ => {}
                })
            })
            .collect();
        let reply = ctx.stores.client.call_with_reply("peerLinks.list", json!({}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let links = result
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|v| v.get("links").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                this.linked = Some(
                    links
                        .iter()
                        .filter(|l| l.get("status").and_then(Value::as_str) != Some("expired"))
                        .filter_map(|l| {
                            Some(Linked {
                                environment_id: l.get("environmentId")?.as_str()?.to_owned(),
                                label: l.get("label").and_then(Value::as_str).unwrap_or("").to_owned(),
                            })
                        })
                        .collect(),
                );
                // `linkRequestInitialMachine`: the machine it names, else the hint's best match.
                if this.choice.is_none() {
                    let linked = this.linked.iter().flatten();
                    this.choice = match (this.item.str("environmentId"), this.item.str("hint")) {
                        (Some(wanted), _) => linked
                            .clone()
                            .find(|l| l.environment_id == wanted)
                            .map(|l| l.environment_id.clone()),
                        (None, Some(hint)) => linked
                            .filter_map(|l| requests::hint_rank(&l.label, hint).map(|rank| (rank, l)))
                            .min_by_key(|(rank, _)| *rank)
                            .map(|(_, l)| l.environment_id.clone()),
                        _ => None,
                    };
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            access: requests::link_default_access(&item),
            ctx,
            item,
            focus: cx.focus_handle(),
            linked: None,
            choice: None,
            address,
            code,
            busy: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn use_existing(&self) -> Option<&Linked> {
        let choice = self.choice.as_deref()?;
        self.linked.iter().flatten().find(|l| l.environment_id == choice)
    }

    fn ready(&self, cx: &App) -> bool {
        self.use_existing().is_some()
            || (!self.address.read(cx).value().trim().is_empty()
                && !self.code.read(cx).value().trim().is_empty())
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.ready(cx) {
            return;
        }
        let address = self.address.read(cx).value().to_string();
        let code = self.code.read(cx).value().to_string();
        let answer = match self.use_existing() {
            Some(linked) => LinkAnswer::Existing(&linked.environment_id),
            None => LinkAnswer::Address {
                url: &address,
                access: &self.access,
                code: &code,
            },
        };
        let Some(payload) = requests::link_answer(&self.item, answer) else {
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let reply = self.ctx.stores.client.call_with_reply("peerLinks.answerRequest", payload);
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    // The card switches to its answered line once the item updates.
                    Ok(Ok(_)) => crate::ui::details::overlay::close(window, cx),
                    Ok(Err(error)) => {
                        this.error = Some(requests::failure_message(&error, TAGS, &t(GENERIC)))
                    }
                    Err(_) => this.error = Some(t(GENERIC)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn radio(id: SharedString, label: String, selected: bool, enabled: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        h_flex()
            .id(id)
            .gap(px(10.))
            .px_3()
            .py_2()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .tw_sm()
            .when(enabled, |r| r.cursor_pointer())
            .child(
                div()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(if selected { theme.primary } else { theme.input })
                    .bg(if selected { theme.primary } else { dialog::control_fill(cx) })
                    .when(selected, |d| {
                        d.child(div().size(px(6.)).rounded_full().bg(theme.primary_foreground))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            )
    }
}

impl Render for LinkDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.busy;
        let picks = picks_machine(&self.item);
        let existing = self.use_existing().cloned();
        let target = existing
            .as_ref()
            .map(|l| l.label.clone())
            .unwrap_or_else(|| requests::link_target_name(&self.item));
        let unnamed = self.item.str("url").is_none() && existing.is_none();
        let title = if picks || unnamed {
            t("Link a machine")
        } else {
            t_with("Link {targetName}", &[("targetName", &target)])
        };
        let close = move |window: &mut Window, cx: &mut App| {
            if !busy {
                crate::ui::details::overlay::close(window, cx)
            }
        };
        let label = |text: String| {
            div()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(text)
        };
        let mut body = v_flex().gap_4();
        if picks {
            let mut list =
                v_flex().gap_2().child(label(crate::i18n::t_ctx("Machine", "label for a list of machines to choose from")));
            for linked in self.linked.iter().flatten() {
                let id = linked.environment_id.clone();
                list = list.child(
                    Self::radio(
                        SharedString::from(format!("link-machine-{id}")),
                        linked.label.clone(),
                        self.choice.as_deref() == Some(id.as_str()),
                        !busy,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choice = Some(id.clone());
                        this.error = None;
                        cx.notify();
                    })),
                );
            }
            list = list.child(
                Self::radio(
                    "link-machine-address".into(),
                    t_jsx("Another address…"),
                    self.choice.is_none(),
                    !busy,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.choice = None;
                    cx.notify();
                })),
            );
            body = body.child(list);
        }
        if existing.is_none() {
            if self.item.str("url").is_none() {
                body = body.child(
                    v_flex()
                        .gap(px(6.))
                        .child(label(t_jsx("Address")))
                        .child(input_frame(&self.address, cx)),
                );
            } else {
                body = body.child(
                    div()
                        .truncate()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(self.item.str("url").unwrap_or("").to_owned()),
                );
            }
            let hint = if unnamed {
                t_jsx("Create a link on a machine: Settings → Sharing & access → Authorized clients → Create link, then paste its code here.")
            } else {
                crate::i18n::t_text(
                    "Create a link on {1}: Settings → Sharing & access → Authorized clients → Create link, then paste its code here.",
                    &[&target],
                    None,
                )
            };
            body = body
                .child(
                    v_flex()
                        .gap(px(6.))
                        .child(label(t_jsx("Pairing code")))
                        .child(input_frame(&self.code, cx))
                        .child(div().tw_xs().text_color(theme.muted_foreground).child(hint)),
                )
                .child(self.render_access(cx));
        } else {
            body = body.child(div().tw_xs().text_color(theme.muted_foreground).child(crate::i18n::t_text(
                "This environment is already linked to {1}. The agent can use that link as it is; change its access in Settings → Environments.",
                &[&target],
                None,
            )));
        }
        if let Some(error) = &self.error {
            body = body.child(error_line(error.clone(), cx));
        }
        let ready = self.ready(cx);
        let submit_label = if busy {
            t("Linking…")
        } else if existing.is_some() {
            t("Use this link")
        } else {
            crate::i18n::t_ctx("Link", "verb, button that links two machines")
        };
        dialog::overlay("link-request", cx)
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close(window, cx);
                }
            })
            .on_click(move |_, window, cx| close(window, cx))
            .child(
                dialog::popup("link-request-popup", 512., cx)
                    .child(dialog::header(
                        title,
                        Some(
                            t("Agents here can then launch, message and wait on threads there. Revoke it in that machine's Sharing & access.")
                                .into(),
                        ),
                        cx,
                    ))
                    .child(div().px_6().pt_1().pb_6().child(body))
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button_with("link-cancel", None, t_jsx("Cancel"), Variant::Outline, !busy, cx)
                                    .when(!busy, |b| {
                                        b.on_click(|_, window, cx| crate::ui::details::overlay::close(window, cx))
                                    }),
                            )
                            .child(
                                dialog::button_with(
                                    "link-submit",
                                    None,
                                    submit_label,
                                    Variant::Primary,
                                    !busy && ready,
                                    cx,
                                )
                                .when(!busy && ready, |b| {
                                    b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                                }),
                            ),
                    ),
            )
    }
}

impl LinkDialog {
    /// `LinkAccessPicker`, as a list of the access levels.
    fn render_access(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (_, description) = requests::access_label(&self.access);
        let mut list = v_flex().gap_1();
        for access in requests::ACCESS_LEVELS {
            let (label, _) = requests::access_label(access);
            let selected = self.access == access;
            let accent = theme.accent;
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("link-access-{access}")))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .tw_sm()
                    .cursor_pointer()
                    .when(selected, |r| r.bg(accent))
                    .hover(move |r| r.bg(accent))
                    .child(
                        lucide(if selected { Lucide::Check } else { Lucide::Minus })
                            .size(px(14.))
                            .text_color(if selected { theme.foreground } else { transparent_black() }),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.access = access.to_owned();
                        cx.notify();
                    })),
            );
        }
        v_flex()
            .gap(px(6.))
            .child(
                div()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t_jsx("What agents here may do there")),
            )
            .child(list)
            .child(div().tw_xs().text_color(theme.muted_foreground).child(format!(
                "{description} {}",
                t_jsx("An agent never gets more access there than its own mode here. Below full access, it can change only threads this link started, not that machine's own threads, projects or settings.")
            )))
            .into_any_element()
    }
}
