//! The request cards an agent's tools put in the timeline: `SecretRequestCard.tsx`,
//! `FeedbackRequestCard.tsx` and `HandoffRequestCard.tsx`. `link.rs` has the link card.

use super::plan::input_frame;
use super::{Cards, Ctx, Size, button, card, error_line, icon_xs, row_icon, work_log_row};
use crate::i18n::{t, t_with};
use crate::model::requests::{self, Display, Outcome};
use crate::model::thread::TurnItem;
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Enter, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashSet;

/// An answered or inherited request: one work log line.
fn answered_row(id: &str, icon: Lucide, label: String, cx: &App) -> AnyElement {
    work_log_row(row_icon(icon, cx), label, None, false, cx)
        .id(SharedString::from(format!("request-{id}")))
        .into_any_element()
}

fn outcome_icon(display: &Display, done: Lucide) -> Lucide {
    match display {
        Display::Elsewhere(_) => Lucide::Lock,
        Display::Answered { outcome: Outcome::Done, .. } => done,
        Display::Answered { outcome: Outcome::Failed, .. } => Lucide::X,
        _ => Lucide::Minus,
    }
}

#[derive(Default)]
pub struct SecretState {
    pub inputs: Vec<Entity<InputState>>,
    pub revealed: HashSet<usize>,
    pub submitting: bool,
    pub error: Option<String>,
}

/// `SecretRequestCard`.
pub fn secret(ctx: &Ctx, item: &TurnItem, window: &mut Window, cx: &mut App) -> AnyElement {
    let display = requests::secret_display(item);
    let label = item.str("label").unwrap_or("").to_owned();
    match &display {
        Display::Pending => {}
        Display::Elsewhere(text) | Display::Answered { label: text, .. } => {
            let icon = outcome_icon(&display, Lucide::Check);
            return answered_row(&item.id, icon, format!("{label} · {text}"), cx);
        }
    }
    let inputs = requests::secret_inputs(item);
    let id = item.id.clone();
    let states: Vec<Entity<InputState>> = ctx.cards.update(cx, |cards, cx| {
        let state = cards.secrets.entry(id.clone()).or_default();
        inputs
            .iter()
            .enumerate()
            .map(|(index, input)| {
                Cards::input(&mut state.inputs, index, &input.placeholder, input.secret, window, cx)
            })
            .collect()
    });
    let theme = cx.theme().clone();
    let state = ctx.cards.read(cx).secrets.get(&id);
    let submitting = state.is_some_and(|s| s.submitting);
    let error = state.and_then(|s| s.error.clone());
    let revealed = state.map(|s| s.revealed.clone()).unwrap_or_default();
    let values: Vec<(String, String)> = inputs
        .iter()
        .zip(&states)
        .map(|(input, state)| (input.key.clone(), state.read(cx).value().to_string()))
        .collect();
    let can_save = requests::secret_answer(item, Some(&values)).is_some();
    let multiple = item.raw.get("fields").is_some();
    let send = {
        let (ctx, item, states, inputs) = (ctx.clone(), item.clone(), states.clone(), inputs.clone());
        move |decline: bool, cx: &mut App| {
            let values: Vec<(String, String)> = inputs
                .iter()
                .zip(&states)
                .map(|(input, state)| (input.key.clone(), state.read(cx).value().to_string()))
                .collect();
            let Some(payload) =
                requests::secret_answer(&item, if decline { None } else { Some(&values) })
            else {
                return;
            };
            let busy = ctx
                .cards
                .read(cx)
                .secrets
                .get(&item.id)
                .is_some_and(|s| s.submitting);
            if busy {
                return;
            }
            let key = item.id.clone();
            ctx.cards.update(cx, |cards, cx| {
                let state = cards.secrets.entry(key.clone()).or_default();
                state.submitting = true;
                state.error = None;
                cx.notify();
            });
            super::call(
                &ctx.stores,
                &ctx.cards,
                "secrets.answerRequest",
                payload,
                move |cards, result, _| {
                    let state = cards.secrets.entry(key).or_default();
                    state.submitting = false;
                    if let Err(error) = result {
                        state.error = Some(requests::failure_message(
                            &error,
                            &["SecretRequestError"],
                            &t("Could not answer the request. Try again."),
                        ));
                    }
                },
                cx,
            );
        }
    };
    let send = std::rc::Rc::new(send);
    let field = |index: usize, input: &requests::SecretInput, cx: &App| {
        let state = &states[index];
        let shown = revealed.contains(&index);
        let toggle = input.secret.then(|| {
            let (cards, id, state) = (ctx.cards.clone(), id.clone(), state.clone());
            icon_xs(
                SharedString::from(format!("secret-reveal-{id}-{index}")),
                if shown { Lucide::EyeOff } else { Lucide::Eye },
                Variant::Ghost,
                !submitting,
                cx,
            )
            .tooltip(crate::ui::widgets::tip(t_with("Show {label}", &[("label", &input.label)])))
            .on_click(move |_, window, cx| {
                let show = cards.update(cx, |cards, cx| {
                    let entry = cards.secrets.entry(id.clone()).or_default();
                    let show = entry.revealed.insert(index);
                    if !show {
                        entry.revealed.remove(&index);
                    }
                    cx.notify();
                    show
                });
                state.update(cx, |state, cx| state.set_masked(!show, window, cx));
            })
        });
        let control = input_frame(state, cx)
            .relative()
            .when(error.is_some(), |f| f.border_color(theme.danger))
            .children(toggle.map(|t| div().absolute().right(px(3.)).top(px(3.)).child(t)));
        if multiple {
            v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(input.label.clone()),
                )
                .child(control)
                .into_any_element()
        } else {
            control.into_any_element()
        }
    };
    let save_button = |cx: &App| {
        let send = send.clone();
        dialog::button_with(
            SharedString::from(format!("secret-save-{}", item.id)),
            None,
            t_jsx("Save securely"),
            Variant::Primary,
            !submitting && can_save,
            cx,
        )
        .when(!submitting && can_save, |b| b.on_click(move |_, _, cx| send(false, cx)))
    };
    let link = requests::secret_link(item).map(|(href, host)| {
        v_flex()
            .min_w_0()
            .items_start()
            .gap(px(6.))
            .child(
                button(
                    SharedString::from(format!("secret-open-{}", item.id)),
                    None,
                    crate::i18n::t_text("Open {1}", &[&host], None),
                    Variant::Outline,
                    Size::Sm,
                    true,
                    cx,
                )
                .child(lucide(Lucide::ExternalLink).size(px(16.)).mx(px(-2.)).text_color(theme.muted_foreground))
                .on_click(move |_, _, cx| cx.open_url(&href)),
            )
            .when_some(item.str("url").map(str::to_owned), |d, url| {
                d.child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(url),
                )
            })
    });
    let reason = item.str("reason").unwrap_or("").trim().to_owned();
    let fields = if multiple {
        v_flex()
            .min_w_0()
            .gap(px(10.))
            .children(inputs.iter().enumerate().map(|(i, input)| field(i, input, cx)))
            .into_any_element()
    } else {
        h_flex()
            .min_w_0()
            .gap_2()
            .child(div().flex_1().min_w_0().child(field(0, &inputs[0], cx)))
            .child(save_button(cx))
            .into_any_element()
    };
    let decline = {
        let send = send.clone();
        button(
            SharedString::from(format!("secret-decline-{}", item.id)),
            None,
            t_jsx("Decline"),
            Variant::GhostMuted,
            Size::Xs,
            !submitting,
            cx,
        )
        .when(!submitting, |b| b.on_click(move |_, _, cx| send(true, cx)))
    };
    let submit = send.clone();
    card(cx)
        .id(SharedString::from(format!("secret-{}", item.id)))
        .capture_action(move |_: &Enter, _, cx| submit(false, cx))
        .child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(label),
                )
                .when(!reason.is_empty(), |d| {
                    d.child(div().tw_sm().text_color(theme.muted_foreground).child(reason))
                }),
        )
        .children(link)
        .child(fields)
        .children(error.map(|e| error_line(e, cx)))
        .child(
            h_flex()
                .min_w_0()
                .flex_wrap()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .gap(px(6.))
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(lucide(Lucide::ShieldCheck).size(px(14.)).flex_none())
                        .child(requests::secret_privacy_note(item)),
                )
                .child(
                    h_flex()
                        .ml_auto()
                        .flex_none()
                        .gap_2()
                        .child(decline)
                        .when(multiple, |h| h.child(save_button(cx))),
                ),
        )
        .into_any_element()
}

#[derive(Default)]
pub struct FeedbackState {
    pub include_conversation: bool,
    pub trace_open: bool,
    pub answered_open: bool,
    pub submitting: bool,
    pub error: Option<String>,
}

/// `Switch size="sm"`.
fn switch(checked: bool, enabled: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let thumb = if !checked && theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.background
    };
    div()
        .flex_none()
        .w(px(30.))
        .h(px(18.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(if checked { theme.primary } else { theme.input })
        .when(checked, |d| d.justify_end())
        .when(!enabled, |d| d.opacity(0.64))
        .child(div().size(px(14.)).rounded_full().bg(thumb).shadow_sm())
}

/// `FeedbackPreview`: the report's fields, then its outline folded.
fn feedback_preview(ctx: &Ctx, id: &str, preview: &Value, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let mut grid = v_flex().min_w_0().gap_1().tw_sm();
    for (label, value) in requests::feedback_fields(preview) {
        grid = grid.child(
            h_flex()
                .items_start()
                .gap_3()
                .child(div().w(px(84.)).flex_none().text_color(theme.muted_foreground).child(label))
                .child(div().flex_1().min_w_0().text_color(theme.foreground).child(value)),
        );
    }
    let trace = preview.get("trace").filter(|t| !t.is_null()).map(|trace| {
        let open = ctx.cards.read(cx).feedback.get(id).is_some_and(|s| s.trace_open);
        let (cards, key) = (ctx.cards.clone(), id.to_owned());
        let foreground = theme.foreground;
        let lines = requests::feedback_trace_lines(trace);
        v_flex()
            .child(
                h_flex()
                    .id(SharedString::from(format!("feedback-trace-{id}")))
                    .gap_1()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(foreground))
                    .child(lucide(Lucide::ChevronDown).size(px(14.)))
                    .child(requests::feedback_trace_summary(trace))
                    .on_click(move |_, _, cx| {
                        cards.update(cx, |cards, cx| {
                            let state = cards.feedback.entry(key.clone()).or_default();
                            state.trace_open = !state.trace_open;
                            cx.notify();
                        })
                    }),
            )
            .when(open, |d| {
                d.child(
                    v_flex()
                        .id(SharedString::from(format!("feedback-trace-list-{id}")))
                        .mt_2()
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .gap_1()
                        .font_family(theme.mono_font_family.clone())
                        .tw_xs()
                        .children(lines.into_iter().map(|(line, text)| {
                            v_flex()
                                .min_w_0()
                                .child(div().text_color(theme.muted_foreground).child(line))
                                .children(text.map(|text| {
                                    div()
                                        .mt_0p5()
                                        .mb_1()
                                        .whitespace_normal()
                                        .text_color(theme.foreground)
                                        .child(text)
                                }))
                        })),
                )
            })
    });
    v_flex().min_w_0().gap_2().child(grid).children(trace).into_any_element()
}

/// `FeedbackRequestCard`.
pub fn feedback(ctx: &Ctx, item: &TurnItem, cx: &mut App) -> AnyElement {
    let theme = cx.theme().clone();
    let display = requests::feedback_display(item);
    let state = ctx.cards.read(cx).feedback.get(&item.id);
    let (include, submitting, error, answered_open) = (
        state.is_some_and(|s| s.include_conversation),
        state.is_some_and(|s| s.submitting),
        state.and_then(|s| s.error.clone()),
        state.is_some_and(|s| s.answered_open),
    );
    let toggle_state = |field: fn(&mut FeedbackState)| {
        let (cards, key) = (ctx.cards.clone(), item.id.clone());
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            cards.update(cx, |cards, cx| {
                field(cards.feedback.entry(key.clone()).or_default());
                cx.notify();
            })
        }
    };
    if !matches!(display, Display::Pending) {
        let icon = outcome_icon(&display, Lucide::Check);
        let label = match &display {
            Display::Elsewhere(text) | Display::Answered { label: text, .. } => text.clone(),
            Display::Pending => String::new(),
        };
        let preview = item.raw.get("preview").cloned().unwrap_or(Value::Null);
        return v_flex()
            .child(
                work_log_row(
                    row_icon(icon, cx),
                    format!("{} · {label}", t("Feedback for the T3 team")),
                    Some(row_icon(Lucide::ChevronDown, cx).into_any_element()),
                    false,
                    cx,
                )
                .id(SharedString::from(format!("feedback-{}", item.id)))
                .cursor_pointer()
                .on_click(toggle_state(|s| s.answered_open = !s.answered_open)),
            )
            .when(answered_open, |d| {
                d.child(div().pt_2().pb_1().pl_5().child(feedback_preview(ctx, &item.id, &preview, cx)))
            })
            .into_any_element();
    }
    let send = {
        let (ctx, item) = (ctx.clone(), item.clone());
        move |answer: &'static str, cx: &mut App| {
            let state = ctx.cards.read(cx).feedback.get(&item.id);
            if state.is_some_and(|s| s.submitting) {
                return;
            }
            let include = state.is_some_and(|s| s.include_conversation);
            let key = item.id.clone();
            ctx.cards.update(cx, |cards, cx| {
                let state = cards.feedback.entry(key.clone()).or_default();
                state.submitting = true;
                state.error = None;
                cx.notify();
            });
            super::call(
                &ctx.stores,
                &ctx.cards,
                "agentFeedback.answerRequest",
                json!({"threadId": item.raw.get("threadId"), "turnItemId": item.id, "answer": answer, "includeConversation": include}),
                move |cards, result, _| {
                    let state = cards.feedback.entry(key).or_default();
                    state.submitting = false;
                    if let Err(error) = result {
                        state.error = Some(requests::failure_message(
                            &error,
                            &["AgentFeedbackRequestError"],
                            &t("Could not send your answer. Try again."),
                        ));
                    }
                },
                cx,
            );
        }
    };
    let send = std::rc::Rc::new(send);
    let trace = item.raw.get("conversationTrace").filter(|t| !t.is_null());
    let preview = requests::feedback_preview(item, include);
    let conversation = trace.map(|trace| {
        h_flex()
            .id(SharedString::from(format!("feedback-include-{}", item.id)))
            .min_w_0()
            .justify_between()
            .gap_3()
            .when(!submitting, |h| {
                h.cursor_pointer()
                    .on_click(toggle_state(|s| s.include_conversation = !s.include_conversation))
            })
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().tw_sm().text_color(theme.foreground).child(t_jsx("Include the conversation")))
                    .child(
                        div()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(requests::feedback_conversation_hint(trace)),
                    ),
            )
            .child(switch(include, !submitting, cx))
    });
    let action = |id: &str, label: String, variant: Variant, answer: &'static str, cx: &App| {
        let send = send.clone();
        button(
            SharedString::from(format!("feedback-{id}-{}", item.id)),
            None,
            label,
            variant,
            Size::Sm,
            !submitting,
            cx,
        )
        .when(!submitting, |b| b.on_click(move |_, _, cx| send(answer, cx)))
    };
    card(cx)
        .child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .gap(px(6.))
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(row_icon(Lucide::MessageSquare, cx))
                        .child(t_jsx("Send this report to the T3 team?")),
                )
                .child(
                    div()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("This is everything that leaves your machine. Nothing is sent unless you press Send.")),
                ),
        )
        .children(conversation)
        .child(feedback_preview(ctx, &item.id, &preview, cx))
        .children(error.map(|e| error_line(e, cx)))
        .child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(action("decline", t_jsx("Don't send"), Variant::GhostMuted, "decline", cx))
                .child(action("send", t_jsx("Send"), Variant::Primary, "send", cx)),
        )
        .into_any_element()
}

#[derive(Default)]
pub struct HandoffState {
    pub requested: bool,
    pub options: Option<Result<Vec<Value>, String>>,
    pub picked: Option<String>,
    pub submitting: bool,
    pub error: Option<String>,
}

/// `HandoffRequestCard`.
pub fn handoff(ctx: &Ctx, item: &TurnItem, cx: &mut App) -> AnyElement {
    let display = requests::handoff_display(item);
    if !matches!(display, Display::Pending) {
        let icon = outcome_icon(&display, Lucide::Check);
        let label = match &display {
            Display::Elsewhere(text) | Display::Answered { label: text, .. } => text.clone(),
            Display::Pending => String::new(),
        };
        return answered_row(&item.id, icon, format!("{} · {label}", t("Move this thread")), cx);
    }
    let thread_id = item.str("threadId").unwrap_or(&ctx.thread_id).to_owned();
    let needs_options = !ctx.cards.read(cx).handoffs.get(&item.id).is_some_and(|s| s.requested);
    if needs_options {
        let key = item.id.clone();
        ctx.cards.update(cx, |cards, _| cards.handoffs.entry(key.clone()).or_default().requested = true);
        super::call(
            &ctx.stores,
            &ctx.cards,
            "threadHandoff.options",
            json!({"threadId": thread_id}),
            move |cards, result, _| {
                let state = cards.handoffs.entry(key).or_default();
                state.options = Some(result.map(|v| {
                    v.get("options").and_then(Value::as_array).cloned().unwrap_or_default()
                }).map_err(|e| crate::model::vcs::error_message(&e)));
            },
            cx,
        );
    }
    let theme = cx.theme().clone();
    let state = ctx.cards.read(cx).handoffs.get(&item.id);
    let options: Vec<Value> = state
        .and_then(|s| s.options.as_ref())
        .and_then(|o| o.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    let loading = state.is_none_or(|s| s.options.is_none());
    let options_error = state.and_then(|s| s.options.as_ref()).and_then(|o| o.as_ref().err().cloned());
    let submitting = state.is_some_and(|s| s.submitting);
    let error = state.and_then(|s| s.error.clone()).or(options_error);
    let field = |o: &Value, key: &str| o.get(key).and_then(Value::as_str).map(str::to_owned);
    let usable = |o: &Value| {
        o.get("reason").is_none_or(Value::is_null)
            || o.get("projectSelectionRequired").and_then(Value::as_bool) == Some(true)
    };
    let wanted = state
        .and_then(|s| s.picked.clone())
        .or_else(|| item.str("environmentId").map(str::to_owned));
    // `handoffRequestTarget`.
    let chosen = options
        .iter()
        .find(|o| field(o, "environmentId") == wanted && usable(o))
        .cloned();
    let suggested_project = chosen
        .as_ref()
        .filter(|o| field(o, "environmentId").as_deref() == item.str("environmentId"))
        .and_then(|_| item.str("projectId").map(str::to_owned));
    let needs_project = suggested_project.is_none()
        && chosen
            .as_ref()
            .is_some_and(|o| o.get("projectSelectionRequired").and_then(Value::as_bool) == Some(true));
    let trigger_label = chosen
        .as_ref()
        .and_then(|o| field(o, "label"))
        .unwrap_or_else(|| {
            if loading {
                t("Asking linked machines…")
            } else {
                t("Choose a machine")
            }
        });
    let select_enabled = !submitting && !options.is_empty();
    let trigger = h_flex()
        .id(SharedString::from(format!("handoff-select-{}", item.id)))
        .w_full()
        .h(px(28.))
        .px(px(9.))
        .gap_2()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow())
        .tw_sm()
        .text_color(theme.foreground)
        .when(!select_enabled, |t| t.opacity(0.64))
        .when(select_enabled, |t| t.cursor_pointer())
        .child(div().flex_1().min_w_0().truncate().child(trigger_label))
        .child(lucide(Lucide::ChevronsUpDown).size(px(16.)).text_color(theme.muted_foreground));
    let select = if select_enabled {
        let (cards, key) = (ctx.cards.clone(), item.id.clone());
        Popover::new(SharedString::from(format!("handoff-menu-{}", item.id)))
            .appearance(false)
            .anchor(Anchor::TopLeft)
            .trigger(popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let mut menu = popup::menu(cx);
                for (index, option) in options.iter().enumerate() {
                    let label = field(option, "label").unwrap_or_default();
                    let text = match (field(option, "reason"), usable(option)) {
                        (Some(reason), false) => format!("{label}: {reason}"),
                        _ => label,
                    };
                    let row = popup::item(ElementId::NamedInteger("handoff-option".into(), index as u64), cx)
                        .child(text);
                    menu = menu.child(if usable(option) {
                        let (cards, key, popover) = (cards.clone(), key.clone(), popover.clone());
                        let environment = field(option, "environmentId");
                        row.on_click(move |_, window, cx| {
                            cards.update(cx, |cards, cx| {
                                cards.handoffs.entry(key.clone()).or_default().picked = environment.clone();
                                cx.notify();
                            });
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                        })
                        .into_any_element()
                    } else {
                        row.opacity(0.64).into_any_element()
                    });
                }
                menu.min_w(px(240.))
            })
            .into_any_element()
    } else {
        trigger.into_any_element()
    };
    let answer = {
        let ctx = ctx.clone();
        let key = item.id.clone();
        move |tag: &'static str, payload: Value, cx: &mut App| {
            if ctx.cards.read(cx).handoffs.get(&key).is_some_and(|s| s.submitting) {
                return;
            }
            let key2 = key.clone();
            ctx.cards.update(cx, |cards, cx| {
                let state = cards.handoffs.entry(key2.clone()).or_default();
                state.submitting = true;
                state.error = None;
                cx.notify();
            });
            super::call(&ctx.stores, &ctx.cards, tag, payload, move |cards, result, _| {
                let state = cards.handoffs.entry(key2).or_default();
                state.submitting = false;
                if let Err(error) = result {
                    let message = crate::model::vcs::error_message(&error);
                    state.error = Some(if message.trim().is_empty() {
                        t("The thread could not be moved.")
                    } else {
                        message
                    });
                }
            }, cx);
        }
    };
    let answer = std::rc::Rc::new(answer);
    let not_now = {
        let answer = answer.clone();
        let payload = json!({"threadId": thread_id, "turnItemId": item.id});
        button(
            SharedString::from(format!("handoff-decline-{}", item.id)),
            None,
            t_jsx("Not now"),
            Variant::GhostMuted,
            Size::Sm,
            !submitting,
            cx,
        )
        .when(!submitting, |b| {
            b.on_click(move |_, _, cx| answer("threadHandoff.cancel", payload.clone(), cx))
        })
    };
    let can_move = !submitting && chosen.is_some() && !needs_project;
    let move_button = {
        let answer = answer.clone();
        let environment = chosen.as_ref().and_then(|o| field(o, "environmentId"));
        let mut payload = json!({"threadId": thread_id, "environmentId": environment, "turnItemId": item.id});
        if let Some(project) = &suggested_project {
            payload["projectId"] = json!(project);
        }
        button(
            SharedString::from(format!("handoff-move-{}", item.id)),
            None,
            t_jsx("Move"),
            Variant::Primary,
            Size::Sm,
            can_move,
            cx,
        )
        .when(can_move, |b| {
            b.on_click(move |_, _, cx| answer("threadHandoff.start", payload.clone(), cx))
        })
    };
    card(cx)
        .child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .gap(px(6.))
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(row_icon(Lucide::MonitorUp, cx))
                        .child(t_jsx("Move this thread to another machine?")),
                )
                .child(
                    div()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("It moves with its conversation and its code, uncommitted changes included. This copy becomes read-only.")),
                ),
        )
        .child(select)
        .when(needs_project, |c| {
            c.child(
                div()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        chosen
                            .as_ref()
                            .and_then(|o| field(o, "reason"))
                            .unwrap_or_else(|| t("No project is available on this machine.")),
                    ),
            )
        })
        .children(error.map(|e| error_line(e, cx)))
        .child(h_flex().justify_end().gap_2().child(not_now).child(move_button))
        .into_any_element()
}
