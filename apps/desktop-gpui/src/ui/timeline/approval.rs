//! `TimelinePendingApprovalRow.tsx` with `ApprovalText.tsx` and the inline
//! `ComposerPendingApprovalActions.tsx`, and `ChildThreadApprovals.tsx` above the composer.

use super::{Ctx, Tone, inline_button};
use crate::commands;
use crate::i18n::{t, t_ctx, t_with};
use crate::model::requests::{self, TextPart};
use crate::theme;
use crate::i18n::t_jsx;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::rc::Rc;

/// Answers an approval with a decision.
pub type Respond = Rc<dyn Fn(String, &mut App)>;

/// What an approval asks, from its request and the turn item that carries the prompt.
#[derive(Clone)]
pub struct Approval {
    pub thread_id: String,
    pub request_id: String,
    pub kind: String,
    pub detail: Option<String>,
    pub reason: Option<String>,
    pub app_name: Option<String>,
    pub push_hooks: Option<Value>,
    pub full_access_override: Option<String>,
    pub options: Vec<(String, String, Option<String>)>,
    pub live: bool,
}

impl Approval {
    pub fn from(thread_id: &str, request: &crate::model::thread::RuntimeRequest, item: Option<&crate::model::thread::TurnItem>) -> Self {
        let field = |key: &str| item.and_then(|i| i.str(key)).filter(|s| !s.is_empty()).map(str::to_owned);
        let options = item
            .and_then(|i| i.raw.get("options"))
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .filter_map(|o| {
                        Some((
                            o.get("decision")?.as_str()?.to_owned(),
                            o.get("label").and_then(Value::as_str).unwrap_or("").to_owned(),
                            o.get("warning").and_then(Value::as_str).map(str::to_owned),
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|o| !o.is_empty())
            // The built-in options leave their labels to `option_label`, which translates them.
            .unwrap_or_else(|| {
                ["cancel", "decline", "acceptForSession", "accept"]
                    .into_iter()
                    .map(|d| (d.to_owned(), String::new(), None))
                    .collect()
            });
        Self {
            thread_id: thread_id.to_owned(),
            request_id: request.id.clone(),
            kind: request.kind.clone(),
            detail: field("prompt"),
            reason: field("reason"),
            app_name: field("appName"),
            push_hooks: item.and_then(|i| i.raw.get("pushHooks")).filter(|v| !v.is_null()).cloned(),
            full_access_override: field("fullAccessOverride"),
            options,
            live: request.is_live(),
        }
    }

    /// `APPROVAL_PRESENTATION`: the icon, the row's name and what its text is.
    fn presentation(&self) -> (Lucide, String, String) {
        match self.kind.as_str() {
            "command" => (
                Lucide::Terminal,
                t("Command approval"),
                t_ctx("Command", "noun, shell command awaiting approval"),
            ),
            "file-change" => (Lucide::SquarePen, t("File change approval"), t("File change")),
            "file-read" => (Lucide::Eye, t("File read approval"), t("File to read")),
            "permission" => (Lucide::Wrench, t("App permission approval"), t("Permission request")),
            _ => (Lucide::Hammer, t("App access approval"), t("App access request")),
        }
    }
}

/// A provider option's own label; the built-in options' (`DEFAULT_APPROVAL_OPTIONS`) translated.
fn option_label(decision: &str, label: &str) -> String {
    const RESPONSE: &str = "verb, response to an approval request";
    match (decision, label) {
        (_, label) if !label.is_empty() => label.to_owned(),
        ("cancel", _) => t_ctx("Cancel", RESPONSE),
        ("decline", _) => t_ctx("Decline", RESPONSE),
        ("acceptForSession", _) => t("Always allow this session"),
        ("accept", _) => t_ctx("Approve", RESPONSE),
        (decision, _) => decision.to_owned(),
    }
}

/// One `ApprovalTextBox`: at most 160px tall, scrolling, undrawn characters named.
fn text_box(id: SharedString, parts: &[TextPart], cx: &App) -> AnyElement {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    let mut text = String::new();
    let mut highlights = Vec::new();
    for part in parts {
        let start = text.len();
        text.push_str(&part.text);
        if part.named {
            highlights.push((
                start..text.len(),
                HighlightStyle {
                    color: Some(extra.warning_foreground),
                    background_color: Some(extra.warning.opacity(0.16)),
                    ..Default::default()
                },
            ));
        }
    }
    div()
        .id(id)
        .max_h(px(160.))
        .min_w_0()
        .overflow_y_scroll()
        .font_family(theme.mono_font_family.clone())
        .text_size(px(12.))
        .line_height(px(20.))
        .text_color(theme.foreground)
        .whitespace_normal()
        .child(StyledText::new(text).with_highlights(highlights))
        .into_any_element()
}

/// `ApprovalText`: the text, or its beginning and end with what the middle leaves out.
pub fn approval_text(id: &str, text: &str, cx: &App) -> AnyElement {
    let (head, tail, hidden) = requests::approval_text(text);
    let extra = theme::extra(cx);
    let note = |text: String| div().tw_xs().text_color(extra.warning_foreground).child(text);
    // A box holds eight 20px lines; past them the text scrolls.
    let clips = |parts: &[TextPart]| {
        parts.iter().map(|p| p.text.matches('\n').count()).sum::<usize>() >= 8
    };
    let clipped = clips(&head) || (hidden > 0 && clips(&tail));
    let mut column = v_flex().min_w_0().child(text_box(format!("approval-text-{id}").into(), &head, cx));
    if hidden == 0 && clipped {
        column = column.child(note(t_jsx("Scroll to read all of it.")));
    }
    if hidden > 0 {
        column = column
            .child(note(t_with(
                "{count, plural, one {… {hidden} character in the middle is not shown.} other {… {hidden} characters in the middle are not shown.}} The text ends with:",
                &[("count", &hidden.to_string()), ("hidden", &crate::i18n::number_in(hidden, "en-US"))],
            )))
            .child(text_box(format!("approval-tail-{id}").into(), &tail, cx))
            .when(clipped, |c| c.child(note(t_jsx("Scroll each part to read all of it."))));
    }
    column.into_any_element()
}

/// `ComposerPendingApprovalActions presentation="inline"`: decline and accept as inline buttons,
/// the rest under "More".
pub fn actions(
    approval: &Approval,
    respond: Respond,
    enabled: bool,
    cx: &App,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let primary: Vec<_> = approval
        .options
        .iter()
        .filter(|(d, ..)| d == "decline" || d == "accept")
        .cloned()
        .collect();
    let more: Vec<_> = approval
        .options
        .iter()
        .filter(|(d, ..)| d != "decline" && d != "accept")
        .cloned()
        .collect();
    let warning = theme::extra(cx).warning;
    for (decision, label, warn) in primary {
        let tone = if decision == "accept" { Tone::Default } else { Tone::Muted };
        let respond = respond.clone();
        let label = option_label(&decision, &label);
        let button = inline_button(
            SharedString::from(format!("approve-{}-{decision}", approval.request_id)),
            "",
            tone,
            enabled,
            cx,
        )
        .flex()
        .items_center()
        .gap_0p5()
        .when(warn.is_some(), |b| b.child(lucide(Lucide::TriangleAlert).size(px(12.)).flex_none()))
        .child(label)
        .when_some(warn, |b, warn| b.tooltip(tip(warn)))
        .when(enabled, |b| b.on_click(move |_, _, cx| respond(decision.clone(), cx)));
        out.push(button.into_any_element());
    }
    if !more.is_empty() {
        let trigger = inline_button(
            SharedString::from(format!("approve-more-{}", approval.request_id)),
            t_ctx("More", "button that opens more approval options"),
            Tone::Muted,
            enabled,
            cx,
        );
        if enabled {
            out.push(
                Popover::new(SharedString::from(format!("approve-more-menu-{}", approval.request_id)))
                    .appearance(false)
                    .anchor(Anchor::BottomRight)
                    .trigger(popup::trigger(trigger))
                    .content(move |_, _, cx| {
                        let popover = cx.entity();
                        let mut menu = popup::menu(cx);
                        for (index, (decision, label, warn)) in more.iter().enumerate() {
                            let (respond, popover, decision) =
                                (respond.clone(), popover.clone(), decision.clone());
                            menu = menu.child(
                                popup::item(ElementId::NamedInteger("approve-more".into(), index as u64), cx)
                                    .when(warn.is_some(), |i| {
                                        i.child(lucide(Lucide::TriangleAlert).size(px(12.)).text_color(warning))
                                    })
                                    .child(div().min_w_0().whitespace_normal().child(option_label(&decision, label)))
                                    .when_some(warn.clone(), |i, warn| i.tooltip(tip(warn)))
                                    .on_click(move |_, window, cx| {
                                        respond(decision.clone(), cx);
                                        popover.update(cx, |p, cx| p.dismiss(window, cx));
                                    }),
                            );
                        }
                        menu
                    })
                    .into_any_element(),
            );
        } else {
            out.push(trigger.into_any_element());
        }
    }
    out
}

/// `pushHooksApprovalRows`: the branch, then each hook the push would run.
fn push_hook_rows(push_hooks: &Value, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let code = |text: &str| {
        div()
            .min_w_0()
            .font_family(theme.mono_font_family.clone())
            .text_color(theme.foreground)
            .child(text.to_owned())
    };
    let row = |label: String, value: AnyElement| {
        h_flex()
            .items_start()
            .gap_2()
            .child(div().flex_none().text_color(theme.muted_foreground).child(label))
            .child(value)
    };
    let mut rows = v_flex().gap_0p5();
    if let Some(branch) = push_hooks.get("branch").and_then(Value::as_str) {
        rows = rows.child(row(t_ctx("Branch", "field label"), code(branch).into_any_element()));
    }
    for file in push_hooks.get("files").and_then(Value::as_array).into_iter().flatten() {
        rows = rows.child(row(t("Hook file"), code(file.as_str().unwrap_or("")).into_any_element()));
    }
    for hook in push_hooks.get("commands").and_then(Value::as_array).into_iter().flatten() {
        let name = hook.get("name").and_then(Value::as_str).unwrap_or("");
        let command = hook.get("command").and_then(Value::as_str).unwrap_or("");
        rows = rows.child(row(
            t_ctx("Configured hook", "a hook Git's configuration defines"),
            h_flex()
                .gap_1()
                .child(name.to_owned())
                .child(code(command))
                .into_any_element(),
        ));
    }
    rows.into_any_element()
}

/// The approval's details under its text: app, reason, the waiting line and its answers.
fn details(approval: &Approval, respond: Respond, responding: bool, cx: &App) -> Div {
    let theme = cx.theme().clone();
    let extra = theme::extra(cx);
    let warning = extra.warning;
    let mut line = h_flex().flex_wrap().gap_x_2().gap_y_1();
    if approval.live {
        line = line
            .child(
                h_flex()
                    .gap_1()
                    .text_color(warning)
                    .child(lucide(Lucide::Shield).size(px(12.)).flex_none())
                    .child(t_jsx("Waiting for approval")),
            )
            .child(div().text_color(theme.muted_foreground).child("·"))
            .children(actions(approval, respond, !responding, cx));
    } else {
        line = line.child(
            div()
                .text_color(warning)
                .child(t_jsx("Provider process is gone. Interrupt or restart the run to respond.")),
        );
    }
    if let Some(reason) = approval.full_access_override.as_deref() {
        let explanation = if reason == "ask_rule" {
            t("Full access skips approvals, but an ask rule in the agent's own settings matches this action, so it still asks. Remove or narrow that rule to stop these prompts.")
        } else {
            t("Full access skips approvals, but the agent still stops for a few safety checks of its own that no setting can skip, such as a delete whose path it can't verify. T3 Code can't turn these off, so check the request and approve it if it's what you expect.")
        };
        line = line.child(
            inline_button(
                SharedString::from(format!("approval-why-{}", approval.request_id)),
                t("Why am I being asked this?"),
                Tone::Muted,
                true,
                cx,
            )
            .tooltip(tip(explanation)),
        );
    }
    v_flex()
        .ml(px(30.))
        .min_w_0()
        .gap_1()
        .pb_1()
        .tw_xs()
        .when_some(approval.push_hooks.clone(), |d, hooks| d.child(push_hook_rows(&hooks, cx)))
        .when_some(approval.app_name.clone(), |d, app| {
            d.child(div().text_color(theme.muted_foreground).child(app))
        })
        .when_some(approval.reason.clone(), |d, reason| {
            d.child(div().text_color(theme.muted_foreground).child(reason))
        })
        .child(line)
}

/// `respondToApproval` for the routed thread, marked as responding until the server answers.
pub fn responder(ctx: &Ctx, thread_id: &str, request_id: &str) -> Respond {
    let (ctx, thread_id, request_id) = (ctx.clone(), thread_id.to_owned(), request_id.to_owned());
    Rc::new(move |decision: String, cx: &mut App| {
        if ctx.cards.read(cx).responding.contains(&request_id) {
            return;
        }
        let key = request_id.clone();
        ctx.cards.update(cx, |cards, cx| {
            cards.responding.insert(key.clone());
            cx.notify();
        });
        super::call(
            &ctx.stores,
            &ctx.cards,
            "orchestration.dispatchCommand",
            commands::respond_approval(&thread_id, &request_id, &decision),
            move |cards, result, cx| {
                cards.responding.remove(&key);
                if let Err(error) = result {
                    crate::state::Stores::get(cx).notify_error(
                        crate::model::vcs::error_message(&error),
                        cx,
                    );
                }
            },
            cx,
        );
    })
}

/// `TimelinePendingApprovalRow`.
pub fn row(ctx: &Ctx, approval: &Approval, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let extra = theme::extra(cx);
    let (icon, label, _) = approval.presentation();
    let icon = if approval.push_hooks.is_some() { Lucide::Terminal } else { icon };
    let text = if approval.push_hooks.is_some() {
        div()
            .min_w_0()
            .text_color(theme.foreground)
            .child(t("Run this repository's push hooks?"))
            .into_any_element()
    } else {
        approval_text(
            &approval.request_id,
            approval.detail.as_deref().unwrap_or(&label),
            cx,
        )
    };
    let responding = ctx.cards.read(cx).responding.contains(&approval.request_id);
    let respond = responder(ctx, &approval.thread_id, &approval.request_id);
    super::work_log_row(
        lucide(icon).size(px(16.)).text_color(extra.icon_muted),
        text,
        None,
        true,
        cx,
    )
    .child(details(approval, respond, responding, cx))
    .into_any_element()
}

/// One `ChildApproval`: an approval a subagent or side chat of this thread waits on.
pub fn child(ctx: &Ctx, title: &str, approval: &Approval, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let extra = theme::extra(cx);
    let responding = ctx.cards.read(cx).responding.contains(&approval.request_id);
    let respond = responder(ctx, &approval.thread_id, &approval.request_id);
    let text = if approval.push_hooks.is_some() {
        v_flex()
            .child(div().mb_1().child(t("Run this repository's push hooks?")))
            .children(approval.push_hooks.as_ref().map(|h| push_hook_rows(h, cx)))
            .into_any_element()
    } else {
        approval_text(
            &format!("child-{}", approval.request_id),
            approval.detail.as_deref().unwrap_or(&approval.kind),
            cx,
        )
    };
    v_flex()
        .p_3()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .tw_xs()
        .child(
            div()
                .mb_2()
                .font_weight(FontWeight::MEDIUM)
                .child(crate::i18n::t_text("Approval needed from {1}", &[title], None)),
        )
        .child(text)
        .when_some(approval.app_name.clone(), |d, app| {
            d.child(div().mt_2().text_color(theme.muted_foreground).child(app))
        })
        .when(!approval.live, |d| {
            d.child(
                div()
                    .mt_2()
                    .text_color(extra.warning)
                    .child(t_jsx("Provider process is gone. Interrupt or restart the child thread to respond.")),
            )
        })
        .when_some(approval.reason.clone(), |d, reason| {
            d.child(div().mt_2().text_color(theme.muted_foreground).child(reason))
        })
        .child(
            h_flex()
                .mt_2()
                .flex_wrap()
                .gap_2()
                .children(actions(approval, respond, !responding && approval.live, cx)),
        )
        .into_any_element()
}

/// `ChildThreadApprovals`: the approvals a subagent or side chat of this thread waits on, read
/// from each child's projection once per request, since the shell names only the request.
pub struct ChildApprovals {
    cards: Entity<super::Cards>,
    /// How tall the list above the composer laid out, which the timeline keeps clear.
    pub height: Rc<std::cell::Cell<Pixels>>,
    on_resize: Rc<dyn Fn(&mut App)>,
}

impl ChildApprovals {
    pub fn new(cards: Entity<super::Cards>, on_resize: Rc<dyn Fn(&mut App)>) -> Self {
        Self {
            cards,
            height: Rc::default(),
            on_resize,
        }
    }

    /// Follows the shell: a child asking for approval has its projection read for the request.
    pub fn sync(&self, stores: &crate::state::Stores, thread_id: Option<&str>, cx: &mut App) {
        let Some(thread_id) = thread_id else { return };
        let shell = &stores.shell.read(cx).shell;
        let mut parents = vec![thread_id.to_owned()];
        let mut seen = std::collections::HashSet::from([thread_id.to_owned()]);
        let mut waiting: Vec<(String, String, String)> = Vec::new();
        while let Some(parent) = parents.pop() {
            for thread in &shell.threads {
                let child = thread.lineage.parent_thread_id.as_deref() == Some(parent.as_str())
                    && (thread.lineage.relationship_to_parent.as_deref() == Some("subagent")
                        || thread.lineage.side_chat == Some(true));
                if !child || !seen.insert(thread.id.clone()) {
                    continue;
                }
                parents.push(thread.id.clone());
                let request = thread.pending_runtime_request.as_ref();
                let kind = request.and_then(|r| r.get("kind")).and_then(Value::as_str);
                if kind.is_some_and(|k| k != "user_input" && k != "auth_refresh")
                    && let Some(id) = request.and_then(|r| r.get("id")).and_then(Value::as_str)
                {
                    waiting.push((thread.id.clone(), id.to_owned(), thread.title.clone()));
                }
            }
        }
        let current = &self.cards.read(cx).child_approvals;
        let stale = current.len() != waiting.len()
            || waiting.iter().any(|(child, request, _)| {
                current.get(child).is_none_or(|entry| entry.request_id != *request)
            });
        if !stale {
            return;
        }
        let fetch: Vec<(String, String)> = waiting
            .iter()
            .filter(|(child, request, _)| {
                current.get(child).is_none_or(|entry| entry.request_id != *request)
            })
            .map(|(child, request, _)| (child.clone(), request.clone()))
            .collect();
        self.cards.update(cx, |cards, cx| {
            cards.child_approvals.retain(|child, _| waiting.iter().any(|(c, ..)| c == child));
            for (child, request, title) in &waiting {
                let entry = cards.child_approvals.entry(child.clone()).or_insert_with(|| ChildEntry {
                    request_id: request.clone(),
                    title: title.clone(),
                    approvals: Vec::new(),
                });
                entry.title = title.clone();
                if entry.request_id != *request {
                    entry.request_id = request.clone();
                    entry.approvals.clear();
                }
            }
            cx.notify();
        });
        for (child, request) in fetch {
            let reply = stores
                .client
                .call_with_reply("orchestration.getThreadProjection", serde_json::json!({"threadId": child}));
            let cards = self.cards.downgrade();
            cx.spawn(async move |cx| {
                let Ok(Ok(projection)) = reply.recv().await else { return };
                let mut detail = crate::model::thread::ThreadDetail::default();
                detail.apply(&serde_json::json!({"kind": "snapshot", "snapshotSequence": 0, "projection": projection}));
                let approvals: Vec<Approval> = detail
                    .pending_requests()
                    .into_iter()
                    .filter(|p| p.request.kind != "user_input")
                    .map(|p| Approval::from(&child, p.request, p.item))
                    .collect();
                cx.update(|cx| {
                    let _ = cards.update(cx, |cards, cx| {
                        if let Some(entry) = cards.child_approvals.get_mut(&child)
                            && entry.request_id == request
                        {
                            entry.approvals = approvals;
                            cx.notify();
                        }
                    });
                });
            })
            .detach();
        }
    }

    /// The list above the composer, `max-h-80`, scrolling.
    pub fn render(&self, ctx: &Ctx, cx: &App) -> Option<AnyElement> {
        let cards = ctx.cards.read(cx);
        let mut entries: Vec<&ChildEntry> = cards.child_approvals.values().filter(|e| !e.approvals.is_empty()).collect();
        if entries.is_empty() {
            self.height.set(px(0.));
            return None;
        }
        entries.sort_by(|a, b| a.request_id.cmp(&b.request_id));
        let list = v_flex()
            .id("child-approvals")
            .mb_2()
            .max_h(px(320.))
            .overflow_y_scroll()
            .gap_2()
            .children(entries.iter().flat_map(|entry| {
                entry.approvals.iter().map(|approval| child(ctx, &entry.title, approval, cx))
            }));
        let height = self.height.clone();
        let on_resize = self.on_resize.clone();
        Some(
            div()
                .relative()
                .child(list)
                .child(
                    canvas(
                        move |bounds, _, cx| {
                            if height.get() != bounds.size.height {
                                height.set(bounds.size.height);
                                on_resize(cx);
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element(),
        )
    }
}

/// One child's pending request and the approvals read for it.
pub struct ChildEntry {
    pub request_id: String,
    pub title: String,
    pub approvals: Vec<Approval>,
}
