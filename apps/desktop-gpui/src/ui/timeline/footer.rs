//! The end of the timeline (`ChatView`'s `timelineFooter`): `ThreadNow.tsx`'s lines (a Stop the
//! agent has not finished, subagents waiting on you, background work, the goal),
//! `ThreadStatusLine.tsx` (snoozed, settled), approvals no row shows, and `QueuedRunsControl.tsx`.

use super::{Ctx, Tone, icon_xs, inline_button};
use crate::commands;
use crate::i18n::{t, t_with};
use crate::model::activity::{self, RunStop};
use crate::model::shell::ThreadShell;
use crate::model::thread::ThreadDetail;
use crate::model::timeline::{format_duration, now_ms};
use crate::state::{Toast, ToastKind};
use crate::theme;
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::ui::dialog::Variant;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// A longer queue shows its first messages and a button that shows the rest.
const QUEUE_VISIBLE_ROWS: usize = 3;

#[derive(Default)]
pub struct FooterState {
    pub show_all: bool,
    /// The queued run a Send now or Remove is in flight for.
    pub busy_run: Option<String>,
    pub force_stopping: bool,
    /// A Stop of background work, held until its tasks end or ten seconds pass.
    pub stopping_background: Option<(Vec<String>, Option<i64>)>,
    pub unsnoozing: bool,
    pub unsettling: bool,
    /// The queued automations shown in full.
    pub expanded: std::collections::BTreeSet<String>,
}

/// What the composer lends the queue: the run being edited, and starting or ending an edit.
#[derive(Clone)]
pub struct QueueEdit {
    pub editing_run: Option<String>,
    /// Why editing is blocked, such as an open question.
    pub blocked: Option<&'static str>,
    pub begin: BeginEdit,
    pub cancel: CancelEdit,
    /// Sends a slash command as its own turn (`sendStandaloneCommand`).
    pub send_command: SendCommand,
}

/// Starts editing a queued run with its text.
pub type BeginEdit = Rc<dyn Fn(String, String, &mut Window, &mut App)>;
pub type CancelEdit = Rc<dyn Fn(&mut Window, &mut App)>;
pub type SendCommand = Rc<dyn Fn(&str, &mut App)>;

fn thread<'a>(ctx: &Ctx, cx: &'a App) -> Option<&'a ThreadShell> {
    ctx.stores.shell.read(cx).shell.thread(&ctx.thread_id)
}

/// `useChildThreadInputs`: subagents and side chats of this thread (and theirs) that wait on
/// the user, unless they only wait on a coordinating agent.
fn child_inputs<'a>(ctx: &Ctx, cx: &'a App) -> Vec<&'a ThreadShell> {
    let shell = &ctx.stores.shell.read(cx).shell;
    let mut parents = vec![ctx.thread_id.clone()];
    let mut waiting = Vec::new();
    let mut seen = std::collections::HashSet::new();
    seen.insert(ctx.thread_id.clone());
    while let Some(parent) = parents.pop() {
        for thread in shell.threads.iter() {
            let child = (thread.lineage.parent_thread_id.as_deref() == Some(parent.as_str())
                && (thread.lineage.relationship_to_parent.as_deref() == Some("subagent")
                    || thread.lineage.side_chat == Some(true)))
                || thread
                    .delegated_from
                    .as_ref()
                    .and_then(|d| d.get("threadId"))
                    .and_then(Value::as_str)
                    == Some(parent.as_str());
            if !child || !seen.insert(thread.id.clone()) {
                continue;
            }
            parents.push(thread.id.clone());
            if thread
                .pending_request_kind()
                .is_some_and(|kind| kind != "auth_refresh")
            {
                waiting.push(thread);
            }
        }
    }
    waiting
}

fn has_approval(thread: &ThreadShell) -> bool {
    thread.pending_request_kind().is_some_and(|k| k != "user_input")
}

/// `childThreadInputsTitle`.
fn child_title(children: &[&ThreadShell]) -> String {
    let approvals = children.iter().filter(|c| has_approval(c)).count();
    let need = if approvals == 0 {
        "input"
    } else if approvals == children.len() {
        "approval"
    } else {
        "you"
    };
    let side = children.iter().filter(|c| c.lineage.side_chat == Some(true)).count();
    let kind = if side == children.len() {
        "sideChat"
    } else if side == 0 {
        "subagent"
    } else {
        "thread"
    };
    if children.len() == 1 {
        t_with(
            "{kind, select, sideChat {{need, select, input {Side chat needs input} approval {Side chat needs approval} other {Side chat needs you}}} other {{need, select, input {Subagent needs input} approval {Subagent needs approval} other {Subagent needs you}}}}",
            &[("kind", kind), ("need", need)],
        )
    } else {
        t_with(
            "{kind, select, sideChat {{need, select, input {{count} side chats need input} approval {{count} side chats need approval} other {{count} side chats need you}}} subagent {{need, select, input {{count} subagents need input} approval {{count} subagents need approval} other {{count} subagents need you}}} other {{need, select, input {{count} threads need input} approval {{count} threads need approval} other {{count} threads need you}}}}",
            &[("kind", kind), ("need", need), ("count", &children.len().to_string())],
        )
    }
}

/// Whether a snooze shows (`effectiveSnoozed`), and whether the usage-limit banner holds it.
fn snoozed(thread: &ThreadShell, now: i64) -> Option<(bool, Option<String>)> {
    let until = thread.snoozed_until.as_deref()?;
    let wake = crate::model::timestamp_ms(Some(until))?;
    if wake <= now {
        return None;
    }
    let recovery = thread.limit_recovery.as_ref();
    let held = recovery.is_some_and(|r| {
        r.get("snooze").and_then(Value::as_bool) == Some(true)
            && r.get("runId").and_then(Value::as_str) == thread.latest_run_id.as_deref()
            && crate::model::timestamp_ms(r.get("resetAt").and_then(Value::as_str)) == Some(wake)
    });
    let minute = now - now.rem_euclid(60_000);
    let label = (!activity::indefinite_snooze(until)).then(|| activity::snooze_wake_label(until, minute));
    Some((held, label))
}

/// A key over everything the footer shows, so the row re-measures when it changes; `None` when
/// it shows nothing.
pub fn key(ctx: &Ctx, detail: &ThreadDetail, edit: &QueueEdit, cx: &App) -> Option<u64> {
    let shell_thread = thread(ctx, cx);
    let shows = !detail.queued_runs().is_empty()
        || activity::run_stop(detail).is_some()
        || shell_thread.is_some_and(|t| {
            !t.pending_background_tasks.is_empty()
                || t.goal.is_some()
                || t.settled_override.as_deref() == Some("settled")
                || snoozed(t, now_ms()).is_some_and(|(held, _)| !held)
        })
        || !child_inputs(ctx, cx).is_empty()
        || !unmatched_approvals(detail).is_empty();
    if !shows {
        return None;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for run in detail.queued_runs() {
        run.id.hash(&mut hasher);
        detail.queued_text(run).hash(&mut hasher);
    }
    edit.editing_run.hash(&mut hasher);
    activity::run_stop(detail).map(|s| (s.run_id, s.unresponsive)).hash(&mut hasher);
    activity::queue_workflow(detail).can_send_now.hash(&mut hasher);
    if let Some(thread) = thread(ctx, cx) {
        for task in &thread.pending_background_tasks {
            task.task_id.hash(&mut hasher);
            task.description.hash(&mut hasher);
        }
        thread.goal.as_ref().map(|g| g.to_string()).hash(&mut hasher);
        thread.snoozed_until.hash(&mut hasher);
        thread.settled_override.hash(&mut hasher);
        thread.settled_at.hash(&mut hasher);
    }
    for child in child_inputs(ctx, cx) {
        child.id.hash(&mut hasher);
        child.title.hash(&mut hasher);
        has_approval(child).hash(&mut hasher);
    }
    let cards = ctx.cards.read(cx);
    let state = &cards.footer;
    (state.show_all, &state.busy_run, state.force_stopping, state.unsnoozing, state.unsettling)
        .hash(&mut hasher);
    state.stopping_background.is_some().hash(&mut hasher);
    state.expanded.hash(&mut hasher);
    unmatched_approvals(detail).len().hash(&mut hasher);
    Some(hasher.finish())
}

/// Whether the footer reads the clock (a Stop's or background work's elapsed time).
pub fn ticks(ctx: &Ctx, detail: &ThreadDetail, cx: &App) -> bool {
    activity::run_stop(detail).is_some()
        || thread(ctx, cx).is_some_and(|t| !t.pending_background_tasks.is_empty())
}

/// Pending approvals no timeline row shows (`unmatchedPendingApprovals`).
fn unmatched_approvals(detail: &ThreadDetail) -> Vec<(String, Option<usize>)> {
    detail
        .pending_requests()
        .into_iter()
        .filter(|p| p.request.kind != "user_input")
        .filter(|p| p.item.is_none_or(|item| !item.in_progress() || !detail.visible(item)))
        .map(|p| {
            (
                p.request.id.clone(),
                p.item.and_then(|item| detail.items.iter().position(|i| i.id == item.id)),
            )
        })
        .collect()
}

/// `ThreadNowLine`: icon, title, its dimmer detail, then actions.
fn line(
    icon: AnyElement,
    title: AnyElement,
    description: Option<AnyElement>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let detail_color = theme
        .muted_foreground
        .opacity(if theme.is_dark() { 0.6 } else { 0.8 });
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .px_1()
        .pb_2()
        .tw_xs()
        .text_color(theme.muted_foreground)
        .child(div().size(px(14.)).flex_none().flex().items_center().justify_center().child(icon))
        .child(
            h_flex()
                .min_w_0()
                .overflow_hidden()
                .child(div().flex_none().child(title))
                .children(description.map(|d| {
                    div()
                        .min_w_0()
                        .ml(px(6.))
                        .truncate()
                        .text_color(detail_color)
                        .child(d)
                })),
        )
        .when(!actions.is_empty(), |l| {
            l.child(h_flex().ml(px(6.)).flex_none().gap(px(10.)).children(actions))
        })
        .into_any_element()
}

fn icon(icon: Lucide, color: Option<Hsla>) -> AnyElement {
    lucide(icon)
        .size(px(14.))
        .when_some(color, |i, c| i.text_color(c))
        .into_any_element()
}

fn elapsed_since(started: Option<i64>) -> Option<String> {
    started.map(|start| format_duration((now_ms() - start).max(1_000)))
}

fn run_stop_line(ctx: &Ctx, stop: &RunStop, cx: &App) -> AnyElement {
    let extra = theme::extra(cx);
    let forcing = ctx.cards.read(cx).footer.force_stopping;
    let can_force = ctx.stores.config.read(cx).config.capability("threadForceStop");
    let mut actions: Vec<AnyElement> = elapsed_since(stop.requested_ms)
        .map(|t| div().child(t).into_any_element())
        .into_iter()
        .collect();
    if stop.unresponsive && can_force {
        let (ctx2, run_id) = (ctx.clone(), stop.run_id.clone());
        actions.push(
            inline_button(
                "force-stop",
                if forcing { t_jsx("Force stopping...") } else { t_jsx("Force stop") },
                Tone::Default,
                !forcing,
                cx,
            )
            .when(!forcing, |b| b.on_click(move |_, _, cx| force_stop(&ctx2, &run_id, cx)))
            .into_any_element(),
        );
    }
    if stop.unresponsive {
        line(
            icon(Lucide::TriangleAlert, Some(extra.warning_foreground)),
            div().child(t_jsx("Agent not responding to Stop")).into_any_element(),
            Some(div().child(t_jsx("It may be short on memory. Force stop kills its processes.")).into_any_element()),
            actions,
            cx,
        )
    } else {
        line(icon(Lucide::CircleStop, None), div().child(t("Stopping")).into_any_element(), None, actions, cx)
    }
}

/// `useForceStopThread`: `orchestration.forceStopThread` for the run that ignored Stop.
fn force_stop(ctx: &Ctx, run_id: &str, cx: &mut App) {
    ctx.cards.update(cx, |cards, cx| {
        cards.footer.force_stopping = true;
        cx.notify();
    });
    let stores = ctx.stores.clone();
    super::call(
        &ctx.stores,
        &ctx.cards,
        "orchestration.forceStopThread",
        json!({"threadId": ctx.thread_id, "runId": run_id}),
        move |cards, result, cx| {
            cards.footer.force_stopping = false;
            match result {
                Err(error) => {
                    stores.show_toast(
                        Toast::error(t("Could not force stop the agent"))
                            .error_description(crate::model::vcs::error_message(&error)),
                        cx,
                    );
                }
                Ok(value) => {
                    let others = value
                        .get("sharedWithThreadIds")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    match value.get("outcome").and_then(Value::as_str) {
                        Some("releasing") => stores.toast(
                            ToastKind::Info,
                            t("Turn stopped; the agent is still shutting down"),
                            None,
                            Some(5),
                            cx,
                        ),
                        Some("shared") => stores.toast(
                            ToastKind::Info,
                            t("Turn stopped; the agent process kept running"),
                            Some(
                                t_with(
                                    "{others, plural, =0 {It is shared with other working threads. Stop those to free it.} one {It is shared with {others} working thread. Stop that thread to free it.} other {It is shared with {others} working threads. Stop those to free it.}}",
                                    &[("others", &crate::i18n::number(others))],
                                )
                                .into(),
                            ),
                            Some(5),
                            cx,
                        ),
                        _ => {}
                    }
                }
            }
        },
        cx,
    );
}

fn child_input_line(ctx: &Ctx, children: &[&ThreadShell], cx: &App) -> AnyElement {
    let info = theme::extra(cx).info_foreground;
    let first = children[0];
    let approvals = has_approval(first);
    let open = |id: &str, label: String, tone: Tone, cx: &App| {
        let (stores, current, target) = (ctx.stores.clone(), ctx.thread_id.clone(), id.to_owned());
        inline_button(SharedString::from(format!("child-input-{id}-{label}")), label, tone, true, cx)
            .on_click(move |_, _, cx| super::open_thread(&stores, &current, &target, false, cx))
    };
    let mut titles = h_flex().min_w_0().gap_1();
    for (index, child) in children.iter().enumerate() {
        let comma = index + 1 < children.len();
        titles = titles.child(
            h_flex()
                .flex_none()
                .child(open(&child.id, child.title.clone(), Tone::Muted, cx))
                .when(comma, |h| h.child(",")),
        );
    }
    line(
        icon(if approvals { Lucide::ShieldQuestionMark } else { Lucide::MessageCircle }, Some(info)),
        div().child(child_title(children)).into_any_element(),
        Some(titles.into_any_element()),
        vec![open(
            &first.id,
            if approvals { t_jsx("Open approval") } else { t_jsx("Open question") },
            Tone::Default,
            cx,
        )
        .into_any_element()],
        cx,
    )
}

fn background_line(ctx: &Ctx, detail: &ThreadDetail, thread: &ThreadShell, cx: &App) -> Option<AnyElement> {
    let tasks = &thread.pending_background_tasks;
    let work = activity::background_work(tasks)?;
    let stopping = ctx
        .cards
        .read(cx)
        .footer
        .stopping_background
        .as_ref()
        .is_some_and(|(ids, retry)| {
            retry.is_none_or(|at| now_ms() < at) && tasks.iter().any(|t| ids.contains(&t.task_id))
        });
    // The item behind each task, for subagent progress and a lone task's start.
    let item_for = |task_id: &str| {
        let task = tasks.iter().find(|t| t.task_id == task_id)?;
        if let Some(id) = &task.item_id {
            return detail.items.iter().rev().find(|item| item.id == *id);
        }
        let key = task.native_item_id.as_deref().unwrap_or(&task.task_id);
        detail.items.iter().rev().find(|item| {
            item.raw
                .pointer("/nativeItemRef/nativeId")
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty())
                .unwrap_or(&item.id)
                == key
        })
    };
    let rows: Vec<(String, Option<String>, Option<i64>, i64)> = work
        .items
        .iter()
        .map(|w| {
            let item = item_for(&w.task_id);
            let subagent = item.filter(|i| i.kind == "subagent");
            let activity = subagent
                .and_then(|i| i.str("progress"))
                .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|p| !p.is_empty());
            (
                w.label.clone(),
                activity,
                item.and_then(|i| crate::model::timestamp_ms(i.str("startedAt"))),
                subagent.and_then(|i| i.updated_ms()).unwrap_or(0),
            )
        })
        .collect();
    let description = if let [(_, activity, ..)] = rows.as_slice() {
        activity.clone()
    } else if let Some((label, Some(activity), ..)) = rows.iter().filter(|r| r.1.is_some()).max_by_key(|r| r.3) {
        Some(format!("{label}: {activity}"))
    } else {
        Some(rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>().join(", "))
    };
    let started = (rows.len() == 1).then(|| rows[0].2).flatten();
    let commands_only = work.items.iter().all(|w| w.kind != "subagent");
    let running = detail.active_run().is_some();
    let mut actions: Vec<AnyElement> = elapsed_since(started)
        .map(|t| div().child(t).into_any_element())
        .into_iter()
        .collect();
    let (ctx2, tasks2) = (ctx.clone(), tasks.clone());
    actions.push(
        inline_button("background-details", t_jsx("Details"), Tone::Default, true, cx)
            .on_click(move |_, window, cx| super::background::BackgroundDialog::open(&ctx2, &tasks2, window, cx))
            .into_any_element(),
    );
    let enabled = !running && !stopping;
    let (ctx3, task_ids, latest) = (
        ctx.clone(),
        tasks.iter().map(|t| t.task_id.clone()).collect::<Vec<_>>(),
        detail.runs.iter().max_by_key(|r| r.ordinal).map(|r| r.id.clone()),
    );
    actions.push(
        inline_button(
            "background-stop",
            if stopping { t_jsx("Stopping...") } else { t_jsx_ctx("Stop", "verb, stops background work") },
            Tone::Default,
            enabled,
            cx,
        )
        .when(enabled, |b| {
            b.on_click(move |_, _, cx| {
                let thread_stop = ctx3.stores.config.read(cx).config.capability("threadStop");
                ctx3.cards.update(cx, |cards, cx| {
                    cards.footer.stopping_background = Some((task_ids.clone(), None));
                    cx.notify();
                });
                let ids = task_ids.clone();
                super::call(
                    &ctx3.stores,
                    &ctx3.cards,
                    "orchestration.dispatchCommand",
                    commands::stop(&ctx3.thread_id, latest.as_deref(), thread_stop),
                    move |cards, result, cx| {
                        cards.footer.stopping_background = match result {
                            // `BACKGROUND_WORK_STOP_RETRY_AFTER_MS`.
                            Ok(_) => Some((ids, Some(now_ms() + 10_000))),
                            Err(error) => {
                                crate::state::Stores::get(cx).notify_error(
                                    crate::model::vcs::error_message(&error),
                                    cx,
                                );
                                None
                            }
                        };
                    },
                    cx,
                );
            })
        })
        .into_any_element(),
    );
    Some(line(
        icon(if commands_only { Lucide::Terminal } else { Lucide::CircleDashed }, None),
        div().child(work.title).into_any_element(),
        description.map(|d| div().child(d).into_any_element()),
        actions,
        cx,
    ))
}

fn goal_line(goal: &Value, working: bool, edit: &QueueEdit, cx: &App) -> Option<AnyElement> {
    let presentation = activity::goal(goal, working)?;
    let title = match &presentation.usage {
        Some(usage) => format!("{} · {usage}", presentation.title),
        None => presentation.title.clone(),
    };
    let mut actions = Vec::new();
    if presentation.can_resume && !working {
        let send = edit.send_command.clone();
        actions.push(
            h_flex()
                .gap(px(10.))
                .child(
                    inline_button("goal-resume", t_jsx_ctx("Resume", "verb, resumes the goal"), Tone::Default, true, cx)
                        .on_click(move |_, _, cx| send("/goal resume", cx)),
                )
                .child("·")
                .into_any_element(),
        );
    }
    let send = edit.send_command.clone();
    actions.push(
        inline_button("goal-clear", t_jsx_ctx("Clear", "verb, clears the goal"), Tone::Muted, true, cx)
            .on_click(move |_, _, cx| send("/goal clear", cx))
            .into_any_element(),
    );
    Some(line(
        icon(Lucide::Target, None),
        inline_button("goal-title", title, Tone::Default, true, cx)
            .tooltip(tip(presentation.objective.clone()))
            .into_any_element(),
        Some(div().child(presentation.objective).into_any_element()),
        actions,
        cx,
    ))
}

/// `ThreadStatusLine`: icon, label, then its action after a dot.
fn status_line(icon_name: Lucide, label: String, action: Stateful<Div>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .px_1()
        .pb_2()
        .tw_xs()
        .text_color(theme.muted_foreground)
        .child(lucide(icon_name).size(px(14.)).flex_none())
        .child(div().min_w_0().truncate().child(label))
        .child("·")
        .child(action)
        .into_any_element()
}

fn thread_status(ctx: &Ctx, thread: &ThreadShell, cx: &App) -> Option<AnyElement> {
    let state = &ctx.cards.read(cx).footer;
    let now = now_ms();
    if let Some((held, wake)) = snoozed(thread, now) {
        if held {
            return None;
        }
        let waking = state.unsnoozing;
        let (ctx2, recovery) = (ctx.clone(), thread.limit_recovery.clone());
        let owns = held_by_recovery(thread);
        let action = inline_button("wake-now", if waking { t("Waking...") } else { t("Wake now") }, Tone::Default, !waking, cx)
            .when(!waking, |b| {
                b.on_click(move |_, _, cx| {
                    let command = match (owns, &recovery) {
                        (true, Some(recovery)) => json!({
                            "type": "thread.metadata.update",
                            "commandId": crate::client::new_id(),
                            "threadId": ctx2.thread_id,
                            "limitRecovery": {"runId": recovery.get("runId"), "resetAt": recovery.get("resetAt"), "snooze": false},
                        }),
                        _ => commands::unsnooze(&ctx2.thread_id),
                    };
                    triage(&ctx2, command, true, "Failed to wake thread", cx)
                })
            });
        let label = match wake {
            Some(wake) => t_with("Snoozed, {remaining} left", &[("remaining", &wake)]),
            None => crate::i18n::t_ctx("Snoozed", "thread status"),
        };
        return Some(status_line(Lucide::AlarmClock, label, action, cx));
    }
    if thread.settled_override.as_deref() == Some("settled") {
        let busy = state.unsettling;
        let ctx2 = ctx.clone();
        let action = inline_button("unsettle", if busy { t("Un-settling...") } else { t("Un-settle") }, Tone::Default, !busy, cx)
            .when(!busy, |b| {
                b.on_click(move |_, _, cx| {
                    triage(&ctx2, commands::unsettle(&ctx2.thread_id), false, "Failed to un-settle thread", cx)
                })
            });
        let label = match thread.settled_at.as_deref() {
            Some(at) => t_with("Settled {time}", &[("time", &crate::model::relative_time(at, chrono::Utc::now()))]),
            None => crate::i18n::t_ctx("Settled", "thread status"),
        };
        return Some(status_line(Lucide::CircleCheck, label, action, cx));
    }
    None
}

/// `limitRecoveryOwnsSnooze`: the usage-limit recovery set this snooze.
fn held_by_recovery(thread: &ThreadShell) -> bool {
    let Some(recovery) = thread.limit_recovery.as_ref() else {
        return false;
    };
    recovery.get("snooze").and_then(Value::as_bool) == Some(true)
        && recovery.get("runId").and_then(Value::as_str) == thread.latest_run_id.as_deref()
        && crate::model::timestamp_ms(thread.snoozed_until.as_deref())
            == crate::model::timestamp_ms(recovery.get("resetAt").and_then(Value::as_str))
}

/// Wake or un-settle, toasting a failure.
fn triage(ctx: &Ctx, command: Value, wake: bool, failure: &'static str, cx: &mut App) {
    ctx.cards.update(cx, |cards, cx| {
        if wake {
            cards.footer.unsnoozing = true;
        } else {
            cards.footer.unsettling = true;
        }
        cx.notify();
    });
    let stores = ctx.stores.clone();
    super::call(&ctx.stores, &ctx.cards, "orchestration.dispatchCommand", command, move |cards, result, cx| {
        cards.footer.unsnoozing = false;
        cards.footer.unsettling = false;
        if let Err(error) = result {
            stores.show_toast(
                Toast::error(t(failure))
                    .error_description(crate::model::vcs::error_message(&error))
                    .stacked(),
                cx,
            );
        }
    }, cx);
}

/// `QueuedRunsControl`.
fn queue(ctx: &Ctx, detail: &ThreadDetail, edit: &QueueEdit, cx: &App) -> Option<AnyElement> {
    let queued = detail.queued_runs();
    if queued.is_empty() {
        return None;
    }
    let theme = cx.theme().clone();
    let workflow = activity::queue_workflow(detail);
    let state = &ctx.cards.read(cx).footer;
    let busy = state.busy_run.is_some();
    let collapsible = queued.len() > QUEUE_VISIBLE_ROWS;
    let shown = if collapsible && !state.show_all {
        QUEUE_VISIBLE_ROWS - 1
    } else {
        queued.len()
    };
    let steer_shortcut = crate::ui::keys::label_in(
        "thread.steerQueuedMessage",
        crate::ui::keys::context().set("terminalFocus", false),
        cx,
    );
    let edit_shortcut = crate::ui::keys::label_in(
        "thread.editQueuedMessage",
        crate::ui::keys::context().set("composerFocus", true),
        cx,
    );
    let mut list = v_flex().items_end().gap_3();
    let count = queued.len();
    for (index, run) in queued.iter().take(shown).enumerate() {
        let message = detail
            .items
            .iter()
            .find(|i| i.kind == "user_message" && i.str("messageId") == run.user_message_id.as_deref());
        let text = detail.queued_text(run);
        let preview = if text.trim() == commands::ATTACHMENT_ONLY_PROMPT {
            String::new()
        } else {
            crate::model::prompt::labeled_text(&text).trim().to_owned()
        };
        let editing = edit.editing_run.as_deref() == Some(run.id.as_str());
        let fresh = run.raw.get("freshContext").and_then(Value::as_bool) == Some(true);
        let slash = text.trim_start().starts_with('/');
        let stop_blocks = workflow.stop_requested && !slash;
        let can_send = workflow.can_send_now
            || (workflow.can_promote && !stop_blocks && (!fresh || workflow.promote_skips_compaction));
        let goal = text.trim_start().starts_with("/goal");
        let moves_command_first = slash && !goal;
        let send_tip = match steer_shortcut.clone().filter(|_| index == 0) {
            Some(shortcut) => {
                let shortcut = [("shortcut", shortcut.as_str())];
                if workflow.can_send_now {
                    t_with("Start a turn with this message ({shortcut})", &shortcut)
                } else if workflow.promote_skips_compaction {
                    t_with("Skip compaction and send this message ({shortcut})", &shortcut)
                } else if moves_command_first {
                    t_with("Move this command to the front of the queue ({shortcut})", &shortcut)
                } else {
                    t_with("Send into the current turn ({shortcut})", &shortcut)
                }
            }
            None if workflow.can_send_now => t("Start a turn with this message"),
            None if workflow.promote_skips_compaction => t("Skip compaction and send this message"),
            None if moves_command_first => t("Move this command to the front of the queue"),
            None => t("Send into the current turn"),
        };
        let group: SharedString = format!("queued-{}", run.id).into();
        let automation = message.and_then(|m| crate::ui::chat::automation::presentation(&m.raw));
        let mut controls = h_flex().gap_0p5().pr_1().tw_xs().text_color(theme.muted_foreground);
        if let Some(message) = message {
            let open_task = automation.as_ref().and_then(|a| a.task_id.clone()).map(|task| {
                let stores = ctx.stores.clone();
                inline_button(SharedString::from(format!("queued-open-automation-{}", run.id)), t_jsx("Open automation"), Tone::Muted, true, cx)
                    .on_click(move |_, _, cx| crate::ui::settings::scheduled::open_task_link(&stores, task.clone(), cx))
            });
            controls = controls.child(
                h_flex()
                    .mr_1()
                    .px_1()
                    .gap_2()
                    .invisible()
                    .group_hover(group.clone(), |d| d.visible())
                    .children(open_task)
                    .child(super::row_timestamp(SharedString::from(format!("queued-time-{}", run.id)), message.started_ms(), cx)),
            );
        }
        // `FoldedMessageHeader`: a queued automation folds behind its task's title.
        let fold = automation.as_ref().map(|automation| {
            let expanded = state.expanded.contains(&run.id);
            let summary = crate::ui::chat::automation::summary(&ctx.stores, automation, cx);
            let (cards, run_id) = (ctx.cards.clone(), run.id.clone());
            let header = crate::ui::chat::automation::folded_header(SharedString::from(format!("queued-fold-{}", run.id)), summary, expanded, cx)
                .on_click(move |_, _, cx| {
                    cards.update(cx, |cards, cx| {
                        if !cards.footer.expanded.remove(&run_id) {
                            cards.footer.expanded.insert(run_id.clone());
                        }
                        cx.notify();
                    })
                });
            (header, expanded)
        });
        let folded = fold.as_ref().is_some_and(|(_, expanded)| !expanded);
        let expanded_fold = fold.as_ref().is_some_and(|(_, expanded)| *expanded);
        if can_send && !editing {
            let (ctx2, run_id) = (ctx.clone(), run.id.clone());
            let target = detail.active_run().map(|r| r.id.clone());
            let start = workflow.can_send_now;
            controls = controls.child(
                super::button(
                    SharedString::from(format!("queued-send-{}", run.id)),
                    Some(Lucide::ArrowUp),
                    t_jsx("Send now"),
                    Variant::GhostMuted,
                    super::Size::Xs,
                    !busy,
                    cx,
                )
                .tooltip(tip(send_tip))
                .when(!busy, |b| b.on_click(move |_, _, cx| send_now(&ctx2, &run_id, start, target.as_deref(), cx))),
            );
        }
        if editing {
            let cancel = edit.cancel.clone();
            controls = controls
                .child(div().px_1().text_color(theme.foreground).child(t_jsx("Editing in the composer")))
                .child(
                    super::button(
                        SharedString::from(format!("queued-cancel-edit-{}", run.id)),
                        None,
                        t_jsx("Cancel"),
                        Variant::Ghost,
                        super::Size::Xs,
                        true,
                        cx,
                    )
                    .on_click(move |_, window, cx| cancel(window, cx)),
                );
        } else {
            let guest = message.is_some_and(|m| m.raw.pointer("/context/guest").is_some());
            let can_edit = !guest && !busy && edit.blocked.is_none();
            let edit_tip = edit.blocked.map(t).unwrap_or_else(|| {
                match edit_shortcut.clone().filter(|_| index + 1 == count) {
                    Some(shortcut) => t_with("Edit in the composer ({shortcut})", &[("shortcut", &shortcut)]),
                    None => t("Edit in the composer"),
                }
            });
            let (begin, run_id, full) = (edit.begin.clone(), run.id.clone(), text.clone());
            controls = controls
                .child(
                    icon_xs(SharedString::from(format!("queued-edit-{}", run.id)), Lucide::Pencil, Variant::GhostMuted, can_edit, cx)
                        .tooltip(tip(edit_tip))
                        .when(can_edit, |b| b.on_click(move |_, window, cx| begin(run_id.clone(), full.clone(), window, cx))),
                )
                .child({
                    let (ctx2, run_id) = (ctx.clone(), run.id.clone());
                    icon_xs(SharedString::from(format!("queued-remove-{}", run.id)), Lucide::X, Variant::GhostMuted, !busy, cx)
                        .tooltip(tip(t_jsx("Remove from queue")))
                        .when(!busy, |b| b.on_click(move |_, _, cx| remove(&ctx2, &run_id, cx)))
                });
        }
        let t3code = message.and_then(|m| m.str("createdBy")) == Some("t3code");
        list = list.child(
            v_flex()
                .id(SharedString::from(format!("queued-row-{}", run.id)))
                .group(group)
                .w_full()
                .items_end()
                .gap_1()
                .when(t3code, |d| {
                    d.child(
                        div()
                            .mr_1()
                            .tw_2xs()
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child(t_jsx("Sent by T3 Code")),
                    )
                })
                .child(
                    v_flex()
                        .min_w_0()
                        .max_w(relative(0.8))
                        .when(fold.is_none(), |d| d.px_3().py_2())
                        .when(expanded_fold, |d| d.w(relative(0.8)))
                        .rounded(px(16.))
                        .border_1()
                        .border_dashed()
                        .border_color(if editing {
                            theme.primary.opacity(0.6)
                        } else {
                            theme.muted_foreground.opacity(0.4)
                        })
                        .tw_sm()
                        .text_color(if editing { theme.foreground } else { theme.muted_foreground })
                        .children(fold.map(|(header, _)| header))
                        .when(!preview.is_empty() && !folded, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("queued-body-{}", run.id)))
                                    .when(expanded_fold, |d| d.max_h(px(384.)).overflow_y_scroll().px_3().pb_2())
                                    .whitespace_normal()
                                    .child(preview),
                            )
                        }),
                )
                .child(controls),
        );
    }
    let toggle = collapsible.then(|| {
        let cards = ctx.cards.clone();
        let show_all = state.show_all;
        h_flex().justify_end().pr_1().tw_xs().child(
            inline_button(
                "queued-show-all",
                "",
                Tone::Muted,
                true,
                cx,
            )
            .flex()
            .items_center()
            .gap_0p5()
            .child(if show_all {
                t("Show fewer")
            } else {
                t_with(
                    "{count, plural, one {Show all {count} queued} other {Show all {count} queued}}",
                    &[("count", &crate::i18n::number(count))],
                )
            })
            .child(lucide(if show_all { Lucide::ChevronUp } else { Lucide::ChevronDown }).size(px(14.)))
            .on_click(move |_, _, cx| {
                cards.update(cx, |cards, cx| {
                    cards.footer.show_all = !cards.footer.show_all;
                    cx.notify();
                })
            }),
        )
    });
    Some(
        v_flex()
            .w_full()
            .gap_2()
            .pb_4()
            .child(list)
            .children(toggle)
            .into_any_element(),
    )
}

/// `sendQueuedMessage`: starts the queue with it, or steers it into the running turn.
fn send_now(ctx: &Ctx, run_id: &str, start: bool, target: Option<&str>, cx: &mut App) {
    let command = if start {
        json!({"type": "queued-run.start", "commandId": crate::client::new_id(), "threadId": ctx.thread_id, "runId": run_id})
    } else if let Some(target) = target {
        commands::promote_queued(&ctx.thread_id, run_id, target)
    } else {
        return;
    };
    let run = run_id.to_owned();
    ctx.cards.update(cx, |cards, cx| {
        cards.footer.busy_run = Some(run.clone());
        cx.notify();
    });
    let stores = ctx.stores.clone();
    super::call(&ctx.stores, &ctx.cards, "orchestration.dispatchCommand", command, move |cards, result, cx| {
        cards.footer.busy_run = None;
        if let Err(error) = result {
            stores.show_toast(
                Toast::error(t("Could not send queued message"))
                    .error_description(crate::model::vcs::error_message(&error)),
                cx,
            );
        }
    }, cx);
}

fn remove(ctx: &Ctx, run_id: &str, cx: &mut App) {
    let run = run_id.to_owned();
    ctx.cards.update(cx, |cards, cx| {
        cards.footer.busy_run = Some(run.clone());
        cx.notify();
    });
    super::call(
        &ctx.stores,
        &ctx.cards,
        "orchestration.dispatchCommand",
        commands::cancel_queued(&ctx.thread_id, run_id),
        |cards, _, _| cards.footer.busy_run = None,
        cx,
    );
}

/// The footer row, or `None` when it would show nothing.
pub fn render(ctx: &Ctx, detail: &ThreadDetail, edit: &QueueEdit, cx: &App) -> Option<AnyElement> {
    let shell_thread = thread(ctx, cx);
    let stop = activity::run_stop(detail);
    // A background Stop matters only while that work is still pending.
    let stop = stop.filter(|s| {
        !s.background || shell_thread.is_some_and(|t| !t.pending_background_tasks.is_empty())
    });
    let awaiting = !detail.pending_requests().is_empty();
    let children = child_inputs(ctx, cx);
    let attention = match &stop {
        Some(stop) if stop.unresponsive => Some(run_stop_line(ctx, stop, cx)),
        _ if !children.is_empty() && !awaiting => Some(child_input_line(ctx, &children, cx)),
        _ => None,
    };
    let work = match &stop {
        Some(stop) if !stop.unresponsive => Some(run_stop_line(ctx, stop, cx)),
        _ => shell_thread.and_then(|t| background_line(ctx, detail, t, cx)),
    };
    let working = detail.active_run().is_some();
    let goal = shell_thread
        .and_then(|t| t.goal.as_ref())
        .and_then(|g| goal_line(g, working, edit, cx));
    let status = shell_thread.and_then(|t| thread_status(ctx, t, cx));
    let approvals: Vec<AnyElement> = unmatched_approvals(detail)
        .into_iter()
        .filter_map(|(request_id, _)| {
            let pending = detail.pending_requests();
            let pending = pending.iter().find(|p| p.request.id == request_id)?;
            let approval = super::approval::Approval::from(&ctx.thread_id, pending.request, pending.item);
            Some(super::approval::row(ctx, &approval, cx))
        })
        .collect();
    let queue = queue(ctx, detail, edit, cx);
    let parts: Vec<AnyElement> = [attention, work, goal, status]
        .into_iter()
        .flatten()
        .chain((!approvals.is_empty()).then(|| v_flex().pb_2().children(approvals).into_any_element()))
        .chain(queue)
        .collect();
    (!parts.is_empty()).then(|| v_flex().w_full().children(parts).into_any_element())
}
