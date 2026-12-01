//! `WebhookDeliveriesDialog`: recent requests to a webhook task, and one request's headers,
//! body and the prompt it rendered.

use crate::i18n::{t, t_with};
use crate::ui::settings::kit::jsx;
use super::logic::{self, Tone};
use crate::model::str_field;
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::form;
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

pub enum DeliveriesEvent {
    Close,
}

pub struct Deliveries {
    stores: Stores,
    pub focus: FocusHandle,
    task_id: String,
    title: String,
    list: Option<Result<Vec<Value>, String>>,
    loading: bool,
    selected: Option<String>,
    detail: Option<Result<Value, String>>,
}

impl EventEmitter<DeliveriesEvent> for Deliveries {}

/// A badge's text, fill and border: `bg-success/8 text-success-foreground`, `/16` when dark.
pub fn tone_colors(tone: Tone, cx: &App) -> (Hsla, Hsla, Option<Hsla>) {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let alpha = if theme.is_dark() { 0.16 } else { 0.08 };
    match tone {
        Tone::Success => (extra.success_foreground, extra.success_foreground.opacity(alpha), None),
        Tone::Warning => (extra.warning_foreground, extra.warning.opacity(alpha), None),
        Tone::Error => (extra.error_foreground, theme.danger.opacity(alpha), None),
        Tone::Info => (extra.info_foreground, extra.info_foreground.opacity(alpha), None),
        Tone::Outline => (
            theme.foreground,
            if theme.is_dark() { theme.input.opacity(0.32) } else { theme.background },
            Some(theme.input),
        ),
    }
}

/// `ui/badge.tsx` in a tone, at its default size.
pub fn badge(text: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
    let (color, background, border) = tone_colors(tone, cx);
    div()
        .flex_none()
        .h(px(18.))
        .min_w(px(18.))
        .px(px(3.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_1()
        .border_color(border.unwrap_or(transparent_black()))
        .bg(background)
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(text.into())
}

fn delivery_badge(delivery: &Value, cx: &App) -> Div {
    let pending = delivery.get("pendingWindow").and_then(Value::as_bool) == Some(true);
    let outcome = str_field(delivery, "outcome").unwrap_or_default();
    badge(
        logic::delivery_label(outcome, pending),
        logic::delivery_tone(if pending { "coalesced" } else { outcome }),
        cx,
    )
}

impl Deliveries {
    pub fn new(task: &Value, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            stores: Stores::get(cx),
            focus: cx.focus_handle(),
            task_id: str_field(task, "id").unwrap_or_default().to_owned(),
            title: str_field(task, "title").unwrap_or_default().to_owned(),
            list: None,
            loading: false,
            selected: None,
            detail: None,
        };
        this.refresh(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let reply = self.stores.client.call_with_reply(
            "scheduledTasks.listWebhookDeliveries",
            json!({"id": self.task_id, "acceptAnyOutcome": true}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.list = Some(match result {
                    Ok(value) => Ok(value
                        .get("deliveries")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()),
                    Err(error) => Err(crate::model::vcs::error_message(&error)),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn open(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected = Some(id.clone());
        self.detail = None;
        let reply = self.stores.client.call_with_reply(
            "scheduledTasks.getWebhookDelivery",
            json!({"id": self.task_id, "deliveryId": id, "acceptAnyOutcome": true}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_deref() != Some(id.as_str()) {
                    return;
                }
                this.detail = Some(match result {
                    Ok(value) => Ok(value.get("delivery").cloned().unwrap_or(Value::Null)),
                    Err(error) => Err(crate::model::vcs::error_message(&error)),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_detail(&self, delivery: &Value, cx: &App) -> Div {
        let theme = cx.theme();
        let now = jiff::Timestamp::now();
        let pending = delivery.get("pendingWindow").and_then(Value::as_bool) == Some(true);
        let block = |title: String, body: String| {
            v_flex()
                .gap_1()
                .child(form::label(title.clone(), None, cx))
                .child(
                    div()
                        .id(SharedString::from(format!("delivery-block-{title}")))
                        .max_h(px(256.))
                        .overflow_y_scroll()
                        .rounded(px(6.))
                        .bg(theme.muted)
                        .p_2()
                        .font_family(theme.mono_font_family.clone())
                        .tw_xs()
                        .child(body),
                )
        };
        let headers = delivery
            .get("headers")
            .and_then(Value::as_object)
            .map(|headers| {
                headers
                    .iter()
                    .map(|(name, value)| format!("{name}: {}", value.as_str().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let missing: Vec<&str> = delivery
            .get("missingFields")
            .and_then(Value::as_array)
            .map(|fields| fields.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let error = str_field(delivery, "error");
        let filtered = str_field(delivery, "outcome") == Some("filtered");
        let body = str_field(delivery, "body").unwrap_or_default();
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .tw_sm()
                    .child(delivery_badge(delivery, cx))
                    .child(format!(
                        "{} · {}",
                        str_field(delivery, "method").unwrap_or_default(),
                        logic::relative_label(str_field(delivery, "receivedAt"), now)
                    ))
                    .when(delivery.get("signatureVerified").and_then(Value::as_bool) == Some(true), |d| {
                        d.child(div().text_color(theme.muted_foreground).child(jsx("Signature verified")))
                    }),
            )
            .children(error.map(|error| {
                div()
                    .tw_sm()
                    .text_color(if filtered { theme.muted_foreground } else { theme.danger })
                    .child(error.to_owned())
            }))
            .child(block(
                t(if pending { "Scheduled run" } else { "Prompt sent to the agent" }),
                str_field(delivery, "renderedPrompt")
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        t(if pending {
                            "Run scheduled when the window closes; no run started yet."
                        } else {
                            "No run was started for this request."
                        })
                    }),
            ))
            .when(!missing.is_empty(), |d| {
                d.child(form::muted(t_with("Empty placeholders: {fields}", &[("fields", &missing.join(", "))]), cx))
            })
            .child(block(t("Headers"), headers))
            .children(
                str_field(delivery, "query")
                    .filter(|q| !q.is_empty())
                    .map(|query| block(t("Query"), query.to_owned())),
            )
            .child(block(
                t(if delivery.get("bodyTruncated").and_then(Value::as_bool) == Some(true) {
                    "Body (truncated)"
                } else {
                    "Body"
                }),
                if body.is_empty() { t("(empty)") } else { body.to_owned() },
            ))
    }
}

impl Render for Deliveries {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let now = jiff::Timestamp::now();
        let error = match (&self.selected, &self.list, &self.detail) {
            (None, Some(Err(error)), _) | (Some(_), _, Some(Err(error))) => Some(error.clone()),
            _ => None,
        };
        let body: AnyElement = match (&self.selected, &self.detail, &self.list) {
            (Some(_), None, _) => form::muted(jsx("Loading delivery…"), cx).into_any_element(),
            (Some(_), Some(Ok(delivery)), _) => self.render_detail(delivery, cx).into_any_element(),
            (Some(_), Some(Err(_)), _) => div().into_any_element(),
            (None, _, None) => form::muted(jsx("Loading deliveries…"), cx).into_any_element(),
            (None, _, Some(Ok(list))) if list.is_empty() => {
                form::muted(jsx("No requests yet."), cx).into_any_element()
            }
            (None, _, Some(Ok(list))) => {
                let accent = theme.accent;
                v_flex()
                    .children(list.iter().enumerate().map(|(index, delivery)| {
                        let id = str_field(delivery, "id").unwrap_or_default().to_owned();
                        let missing = delivery
                            .get("missingFields")
                            .and_then(Value::as_array)
                            .map(Vec::len)
                            .unwrap_or(0);
                        let filtered_error = str_field(delivery, "error")
                            .filter(|_| str_field(delivery, "outcome") == Some("filtered"));
                        h_flex()
                            .id(SharedString::from(format!("delivery-{index}")))
                            .when(index > 0, |d| d.border_t_1().border_color(theme.border))
                            .flex_wrap()
                            .gap_2()
                            .py_2()
                            .tw_sm()
                            .cursor_pointer()
                            .hover(move |s| s.bg(accent.opacity(0.4)))
                            .child(delivery_badge(delivery, cx))
                            .child(str_field(delivery, "method").unwrap_or_default().to_owned())
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child(logic::relative_label(str_field(delivery, "receivedAt"), now)),
                            )
                            .children(filtered_error.map(|error| {
                                div().text_color(theme.muted_foreground).child(error.to_owned())
                            }))
                            .when(missing > 0, |d| {
                                d.child(div().text_color(theme.muted_foreground).child(t_with(
                                    "{count, plural, one {{count} empty placeholder} other {{count} empty placeholders}}",
                                    &[("count", &crate::i18n::number(missing))],
                                )))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.open(id.clone(), cx)))
                    }))
                    .into_any_element()
            }
            (None, _, Some(Err(_))) => div().into_any_element(),
        };
        let small = |button: Stateful<Div>| button.h(px(28.)).px(px(9.));
        let secondary = if self.selected.is_some() {
            small(dialog::button("deliveries-back", None, t("Back"), Variant::Outline, cx)).on_click(
                cx.listener(|this, _, _, cx| {
                    this.selected = None;
                    this.detail = None;
                    cx.notify();
                }),
            )
        } else {
            let enabled = !self.loading;
            small(dialog::button_with("deliveries-refresh", None, t("Refresh"), Variant::Outline, enabled, cx))
                .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
        };
        let done = small(dialog::button("deliveries-done", None, t("Done"), Variant::Primary, cx))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DeliveriesEvent::Close)));
        dialog::overlay("webhook-deliveries", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(DeliveriesEvent::Close);
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DeliveriesEvent::Close)))
            .child(
                dialog::popup("webhook-deliveries-popup", 672., cx)
                    .child(
                        dialog::header(
                            crate::i18n::t_text("Deliveries · {1}", &[&self.title], None),
                            Some(jsx("Recent requests to this task's webhook URL.").into()),
                            cx,
                        )
                        .pb_3(),
                    )
                    .child(
                        v_flex()
                            .id("webhook-deliveries-panel")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_6()
                            .pt_1()
                            .pb_6()
                            .gap_4()
                            .children(error.map(|error| form::error(error, cx)))
                            .child(body),
                    )
                    .child(dialog::footer(cx).child(secondary).child(done))
                    .child(
                        dialog::close_button("webhook-deliveries-close", cx)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DeliveriesEvent::Close))),
                    ),
            )
    }
}
