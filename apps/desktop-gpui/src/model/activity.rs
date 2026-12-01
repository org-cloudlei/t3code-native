//! What the timeline says about a thread's live state: a Stop the provider has not finished,
//! background work, the goal and the snooze (`client-runtime/src/state/threadExecution.ts`,
//! `threadSettled.ts`), and how subagents read (`subagentDisplay.ts`, `V2LifecycleRow.tsx`).

use super::thread::{Run, ThreadDetail, TurnItem};
use super::timestamp_ms;
use crate::i18n::{self, t, t_ctx, t_ctx_with, t_with};
use serde_json::Value;

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `RunStopPresentation`.
#[derive(Clone, Debug, PartialEq)]
pub struct RunStop {
    /// The provider did not confirm the stop in time, so Force stop is offered.
    pub unresponsive: bool,
    pub run_id: String,
    pub requested_ms: Option<i64>,
    /// The run already ended; the Stop targeted its background work.
    pub background: bool,
}

/// `presentRunStop`.
pub fn run_stop(detail: &ThreadDetail) -> Option<RunStop> {
    let interruptible = |r: &&Run| matches!(r.status.as_str(), "preparing" | "starting" | "running");
    let active = detail
        .runs
        .iter()
        .filter(interruptible)
        .max_by_key(|r| r.ordinal);
    let latest = detail
        .runs
        .iter()
        .filter(|r| r.status != "queued")
        .max_by_key(|r| r.ordinal);
    let run = active.or(latest)?;
    let mut request: Option<&TurnItem> = None;
    for item in detail.all_items() {
        if item.run_id.as_deref() != Some(run.id.as_str()) {
            continue;
        }
        if item.kind == "run_interrupt_result" {
            return None;
        }
        if item.kind == "run_interrupt_request" {
            request = Some(item);
        }
    }
    let request = request?;
    let unresponsive = request.raw.get("unresponsiveAt").is_some_and(|v| !v.is_null());
    if active.is_none() && !unresponsive {
        return None;
    }
    Some(RunStop {
        unresponsive,
        run_id: run.id.clone(),
        requested_ms: request.started_ms(),
        background: active.is_none(),
    })
}

pub use super::shell::BackgroundTask as Task;

/// `backgroundWorkKindHoldsCompletion`: commands and monitors hold only when awaited.
fn holds(task: &Task) -> bool {
    task.awaited == Some(true) || !matches!(task.kind.as_str(), "command" | "monitor")
}

/// `backgroundWorkHoldsCompletion`.
pub fn holds_completion(tasks: &[Task]) -> bool {
    tasks.iter().any(holds)
}

fn kind_order(kind: &str) -> usize {
    match kind {
        "subagent" => 0,
        "command" => 1,
        "monitor" => 2,
        _ => 3,
    }
}

/// `BACKGROUND_WORK_KINDS[kind].singular`.
pub fn kind_singular(kind: &str) -> String {
    match kind {
        "subagent" => t("subagent"),
        "command" => t("command"),
        "monitor" => t("monitor"),
        "background_task" => t("background task"),
        other => other.replace('_', " "),
    }
}

/// `BackgroundWorkDetails`' `kindLabel`, which titles a task with no description.
pub fn kind_title(kind: &str) -> String {
    const KIND: &str = "kind of background work";
    match kind {
        "subagent" => t_ctx("subagent", KIND),
        "command" => t_ctx("command", KIND),
        "monitor" => t_ctx("monitor", KIND),
        "background_task" => t_ctx("background task", KIND),
        other => other.replace('_', " "),
    }
}

fn kind_count(kind: &str, count: usize) -> String {
    let source = match kind {
        "subagent" => "{count, plural, one {{count} subagent} other {{count} subagents}}",
        "command" => "{count, plural, one {{count} command} other {{count} commands}}",
        "monitor" => "{count, plural, one {{count} monitor} other {{count} monitors}}",
        _ => "{count, plural, one {{count} background task} other {{count} background tasks}}",
    };
    t_with(source, &[("count", &i18n::number(count))])
}

/// `commandDisplayText`: a command's first line, unwrapped from a shell's `-lc '…'`.
pub fn command_display_text(command: &str) -> String {
    let mut text = command.trim();
    for wrapper in ["/bin/bash -lc ", "bash -lc ", "/bin/zsh -lc ", "zsh -lc ", "sh -c ", "bash -c "] {
        if let Some(rest) = text.strip_prefix(wrapper) {
            let rest = rest.trim();
            text = rest
                .strip_prefix('\'')
                .and_then(|r| r.strip_suffix('\''))
                .or_else(|| rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
                .unwrap_or(rest);
        }
    }
    text.to_owned()
}

/// `PendingBackgroundWorkItem`.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkItem {
    pub task_id: String,
    pub kind: String,
    pub label: String,
    pub child_thread_id: Option<String>,
}

/// `PendingBackgroundWorkPresentation`.
#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundWork {
    pub title: String,
    pub items: Vec<WorkItem>,
    pub waiting: bool,
}

/// `presentPendingBackgroundWork`.
pub fn background_work(tasks: &[Task]) -> Option<BackgroundWork> {
    if tasks.is_empty() {
        return None;
    }
    let waiting = holds_completion(tasks);
    let mut items: Vec<WorkItem> = tasks
        .iter()
        .map(|task| {
            let label = task.description.as_deref().map(str::trim).map(|d| match task.kind.as_str() {
                "subagent" => display_title(d).trim().to_owned(),
                "command" | "monitor" => command_display_text(d),
                _ => d.to_owned(),
            });
            WorkItem {
                task_id: task.task_id.clone(),
                kind: task.kind.clone(),
                label: label
                    .filter(|l| !l.is_empty())
                    .unwrap_or_else(|| kind_singular(&task.kind)),
                child_thread_id: (task.kind == "subagent")
                    .then(|| task.child_thread_id.clone())
                    .flatten(),
            }
        })
        .collect();
    items.sort_by_key(|item| kind_order(&item.kind));
    if let [only] = items.as_slice() {
        let named = only.label != kind_singular(&only.kind);
        let title = if named {
            let label = [("label", only.label.as_str())];
            if waiting { t_with("Waiting · {label}", &label) } else { t_with("Running · {label}", &label) }
        } else {
            match (only.kind.as_str(), waiting) {
                ("subagent", true) => t("Waiting on a subagent"),
                ("subagent", false) => t("Running a subagent"),
                ("command", true) => t("Waiting on a command"),
                ("command", false) => t("Running a command"),
                ("monitor", true) => t("Waiting on a monitor"),
                ("monitor", false) => t("Running a monitor"),
                (_, true) => t("Waiting on a background task"),
                (_, false) => t("Running a background task"),
            }
        };
        return Some(BackgroundWork {
            title,
            items,
            waiting,
        });
    }
    let mut counts: Vec<(String, usize)> = Vec::new();
    for item in &items {
        match counts.iter_mut().find(|(kind, _)| *kind == item.kind) {
            Some((_, count)) => *count += 1,
            None => counts.push((item.kind.clone(), 1)),
        }
    }
    let parts: Vec<String> = counts.iter().map(|(k, c)| kind_count(k, *c)).collect();
    let groups = match parts.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => t_with("{items} and {last}", &[("items", &rest.join(", ")), ("last", last)]),
    };
    let groups = [("groups", groups.as_str())];
    Some(BackgroundWork {
        title: if waiting { t_with("Waiting on {groups}", &groups) } else { t_with("Running {groups}", &groups) },
        items,
        waiting,
    })
}

/// `ProviderGoalPresentation`.
#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    pub title: String,
    pub objective: String,
    pub usage: Option<String>,
    pub can_resume: bool,
}

fn goal_tokens(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    let thousands = (tokens as f64 / 1_000.).round() as u64;
    if thousands < 1_000 {
        return format!("{thousands}k");
    }
    let millions = format!("{:.1}", tokens as f64 / 1_000_000.);
    format!("{}m", millions.trim_end_matches(".0"))
}

/// `presentProviderGoal`.
pub fn goal(goal: &Value, working: bool) -> Option<Goal> {
    let objective = str_of(goal, "objective")?.to_owned();
    let status = str_of(goal, "status").unwrap_or("active");
    let mut usage = Vec::new();
    if let Some(used) = goal.get("tokensUsed").and_then(Value::as_u64).filter(|u| *u > 0) {
        usage.push(match goal.get("tokenBudget").and_then(Value::as_u64) {
            Some(budget) => t_with(
                "{used} / {budget} tokens",
                &[("used", &goal_tokens(used)), ("budget", &goal_tokens(budget))],
            ),
            None => t_with("{used} tokens", &[("used", &goal_tokens(used))]),
        });
    }
    if let Some(seconds) = goal.get("timeUsedSeconds").and_then(Value::as_i64).filter(|s| *s >= 60) {
        usage.push(super::timeline::format_duration(seconds * 1_000));
    }
    if let Some(checks) = goal.get("checks").and_then(Value::as_u64).filter(|c| *c > 0) {
        usage.push(t_with(
            "{count, plural, one {{count} check} other {{count} checks}}",
            &[("count", &i18n::number(checks))],
        ));
    }
    let title = if status == "active" && !working {
        t("Goal set")
    } else {
        match status {
            "paused" => t("Goal paused"),
            "blocked" => t("Goal blocked"),
            "usage_limited" => t("Goal hit a usage limit"),
            "budget_limited" => t("Goal reached its token budget"),
            "complete" => t("Goal complete"),
            _ => t("Pursuing goal"),
        }
    };
    Some(Goal {
        title,
        objective,
        usage: (!usage.is_empty()).then(|| usage.join(" · ")),
        can_resume: status != "active" && status != "complete",
    })
}

/// `isIndefiniteSnooze`: a snooze until the far future reads as no end.
pub fn indefinite_snooze(until: &str) -> bool {
    let far = timestamp_ms(Some("9999-12-31T23:59:59.000Z"));
    timestamp_ms(Some(until)).zip(far).is_some_and(|(at, far)| at >= far)
}

/// `snoozeWakeLabel`, against minute-floored clocks.
pub fn snooze_wake_label(until: &str, now_ms: i64) -> String {
    if indefinite_snooze(until) {
        return "∞".into();
    }
    let now = || t_ctx("now", "a snoozed thread wakes now");
    let Some(wake) = timestamp_ms(Some(until)) else {
        return now();
    };
    if wake <= now_ms {
        return now();
    }
    let minutes = (wake.div_euclid(60_000) - now_ms.div_euclid(60_000)).max(1);
    if minutes < 60 {
        t_with("{minutes}m", &[("minutes", &minutes.to_string())])
    } else if minutes < 24 * 60 {
        t_with("{hours}h", &[("hours", &((minutes as f64 / 60.).ceil() as i64).to_string())])
    } else {
        t_with("{days}d", &[("days", &((minutes as f64 / (24. * 60.)).ceil() as i64).to_string())])
    }
}

/// `runStopReasonLabel`: the two reasons T3 Code writes, else the agent's own words.
pub fn stop_reason_label(reason: &str) -> String {
    match reason {
        "Stopped by user" => t("Stopped by user"),
        "Stopped by the provider" => t("Stopped by the provider"),
        _ => reason.to_owned(),
    }
}

/// `formatSubagentDisplayTitle`.
pub fn display_title(title: &str) -> String {
    let trimmed = {
        let lower = title.to_lowercase();
        if lower.starts_with("subagent:") {
            title["subagent:".len()..].trim_start().to_owned()
        } else {
            title.to_owned()
        }
    };
    let Some(path) = trimmed.strip_prefix("/root/") else {
        return trimmed;
    };
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if name.is_empty() {
        return trimmed;
    }
    let name = name
        .split(|c: char| c == '_' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() { trimmed } else { name }
}

/// `subagentCardDetail`: a one-line preview of progress or the result.
pub fn card_detail(detail: Option<&str>) -> Option<String> {
    let detail = detail?;
    if detail.to_lowercase().starts_with("child task ended with status") {
        return None;
    }
    let mut out = String::new();
    let mut rest = detail;
    // Markdown links read as their text.
    while let Some(open) = rest.find('[') {
        let image = rest[..open].ends_with('!');
        let head = if image { &rest[..open - 1] } else { &rest[..open] };
        let after = &rest[open + 1..];
        match after.find("](").and_then(|close| {
            let target = &after[close + 2..];
            target.find(')').map(|end| (close, close + 2 + end + 1))
        }) {
            Some((close, end)) => {
                out.push_str(head);
                out.push_str(&after[..close]);
                rest = &after[end..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    let lines: Vec<String> = out
        .replace('`', "")
        .lines()
        .map(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .map(str::to_owned)
                .unwrap_or_else(|| line.to_owned())
        })
        .collect();
    let text = lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

pub fn is_live(status: &str) -> bool {
    matches!(status, "pending" | "running" | "waiting")
}

pub fn is_settled(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled" | "interrupted")
}

/// `STATUS_VISUALS[status].label`.
pub fn status_label(status: &str) -> String {
    const STATUS: &str = "subagent status";
    match status {
        "pending" => t_ctx("Queued", STATUS),
        "running" => t_ctx("Running", STATUS),
        "waiting" => t_ctx("Waiting", STATUS),
        "idle" => t_ctx("Idle · resumable", STATUS),
        "completed" => t_ctx("Completed", STATUS),
        "failed" => t_ctx("Failed", STATUS),
        _ => t_ctx("Stopped", STATUS),
    }
}

/// `subagentGroupSummary`: whether any member works or failed.
pub fn group_active(statuses: &[&str]) -> bool {
    statuses.iter().any(|s| is_live(s))
}

/// `summarizeSubagentStatuses`.
pub fn status_summary(statuses: &[&str]) -> String {
    let mut counts = [0usize; 5];
    for status in statuses {
        let slot = match *status {
            "pending" | "running" | "waiting" => 0,
            "completed" => 1,
            "failed" => 2,
            "idle" => 4,
            _ => 3,
        };
        counts[slot] += 1;
    }
    ["{count} working", "{count} done", "{count} failed", "{count} stopped", "{count} idle"]
        .iter()
        .zip(counts)
        .filter(|(_, count)| *count > 0)
        .map(|(source, count)| t_with(source, &[("count", &i18n::number(count))]))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `deriveSubagentElapsedMs`.
pub fn elapsed_ms(status: &str, started_ms: Option<i64>, completed_ms: Option<i64>, now_ms: i64) -> Option<i64> {
    let start = started_ms?;
    let end = if is_live(status) { now_ms } else { completed_ms? };
    Some((end - start).max(0))
}

/// `AgentElapsed`'s `formatElapsedSeconds`.
pub fn format_elapsed_seconds(ms: i64) -> String {
    let seconds = (ms / 1000).max(0);
    let minutes = seconds / 60;
    if minutes == 0 {
        return t_ctx_with("{seconds}s", "elapsed time, seconds", &[("seconds", &i18n::number(seconds))]);
    }
    let hours = minutes / 60;
    if hours == 0 {
        return t_ctx_with(
            "{minutes}m {seconds}s",
            "elapsed time, minutes and seconds",
            &[("minutes", &i18n::number(minutes)), ("seconds", &format!("{:02}", seconds % 60))],
        );
    }
    t_ctx_with(
        "{hours}h {minutes}m",
        "elapsed time, hours and minutes",
        &[("hours", &i18n::number(hours)), ("minutes", &format!("{:02}", minutes % 60))],
    )
}

/// `subagentGroupTiming`: the group's earliest start, and its latest end once all ended.
pub fn group_timing(members: &[(&str, Option<i64>, Option<i64>)]) -> (&'static str, Option<i64>, Option<i64>) {
    let start = members.iter().filter_map(|(_, s, _)| *s).min();
    let mut end: Option<i64> = None;
    let mut unknown = false;
    for (_, _, completed) in members {
        match completed {
            Some(ms) => end = Some(end.map_or(*ms, |e: i64| e.max(*ms))),
            None => unknown = true,
        }
    }
    let live = members.iter().any(|(status, ..)| is_live(status));
    (
        if live { "running" } else { "completed" },
        start,
        if live || unknown { None } else { end },
    )
}

/// One side of a context handoff: a provider instance and the model it ran.
#[derive(Clone, Debug, PartialEq)]
pub struct Endpoint {
    pub instance_id: String,
    pub model: Option<String>,
}

/// `resolveHandoffEndpoints`.
pub fn handoff_endpoints(item: &TurnItem, runs: &[Run]) -> (Vec<Endpoint>, Endpoint) {
    let to_instance = item.str("toProviderInstanceId").unwrap_or("").to_owned();
    let handoff_run = item.run_id.as_deref().and_then(|id| runs.iter().find(|r| r.id == id));
    let run_instance = |run: &Run| run.raw.get("providerInstanceId").and_then(Value::as_str).map(str::to_owned);
    let run_model = |run: &Run| run.raw.pointer("/modelSelection/model").and_then(Value::as_str).map(str::to_owned);
    let to_model = item.str("toModel").map(str::to_owned).or_else(|| {
        handoff_run
            .filter(|run| run_instance(run).as_deref() == Some(to_instance.as_str()))
            .and_then(run_model)
    });
    let selections: Vec<Endpoint> = item
        .raw
        .get("fromModelSelections")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|s| {
                    Some(Endpoint {
                        instance_id: str_of(s, "instanceId")?.to_owned(),
                        model: str_of(s, "model").map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let from = if !selections.is_empty() {
        selections
    } else {
        item.raw
            .get("fromProviderInstanceIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|instance| Endpoint {
                instance_id: instance.to_owned(),
                model: runs
                    .iter()
                    .filter(|run| run_instance(run).as_deref() == Some(instance))
                    .filter(|run| handoff_run.is_none_or(|h| run.ordinal < h.ordinal))
                    .max_by_key(|run| run.ordinal)
                    .and_then(run_model),
            })
            .collect()
    };
    (
        from,
        Endpoint {
            instance_id: to_instance,
            model: to_model,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(kind: &str, description: Option<&str>, awaited: bool) -> Task {
        serde_json::from_value(json!({"taskId": format!("t-{kind}"), "kind": kind, "description": description, "awaited": awaited})).unwrap()
    }

    #[test]
    fn background_titles_follow_the_web() {
        let one = background_work(&[task("command", Some("bash -lc 'npm run dev'"), false)]).unwrap();
        assert_eq!(one.title, "Running · npm run dev");
        let unnamed = background_work(&[task("subagent", None, false)]).unwrap();
        assert_eq!(unnamed.title, "Waiting on a subagent");
        let many = background_work(&[
            task("command", None, false),
            task("subagent", Some("Review"), false),
            task("monitor", None, false),
        ])
        .unwrap();
        assert_eq!(many.title, "Waiting on 1 subagent, 1 command and 1 monitor");
    }

    #[test]
    fn goals_read_their_usage() {
        let goal = goal(&json!({"objective": "Ship", "status": "paused", "tokensUsed": 12_400, "tokenBudget": 2_000_000, "checks": 2}), false).unwrap();
        assert_eq!(goal.title, "Goal paused");
        assert_eq!(goal.usage.as_deref(), Some("12k / 2m tokens · 2 checks"));
        assert!(goal.can_resume);
    }

    #[test]
    fn wake_labels_round_up() {
        let now = 1_000 * 60_000;
        assert_eq!(snooze_wake_label("9999-12-31T23:59:59.000Z", now), "∞");
        let at = |minutes: i64| {
            chrono::DateTime::from_timestamp_millis(now + minutes * 60_000)
                .unwrap()
                .to_rfc3339()
        };
        assert_eq!(snooze_wake_label(&at(5), now), "5m");
        assert_eq!(snooze_wake_label(&at(61), now), "2h");
        assert_eq!(snooze_wake_label(&at(60 * 30), now), "2d");
    }

    #[test]
    fn subagent_text() {
        assert_eq!(display_title("Subagent: /root/work/code_reviewer/"), "Code Reviewer");
        assert_eq!(
            card_detail(Some("- Read [the file](a.md)\n- `ran` it")).as_deref(),
            Some("Read the file ran it")
        );
        assert_eq!(status_summary(&["running", "completed", "completed", "failed"]), "1 working · 2 done · 1 failed");
        assert_eq!(format_elapsed_seconds(125_000), "2m 05s");
    }
}

/// `deriveThreadQueueWorkflowState`: what a queued message's "Send now" may do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QueueWorkflow {
    /// Nothing runs, so it starts its own turn.
    pub can_send_now: bool,
    /// The running turn takes it as a steer.
    pub can_promote: bool,
    pub promote_skips_compaction: bool,
    /// A Stop has reached the run; only slash commands still promote.
    pub stop_requested: bool,
}

pub fn queue_workflow(detail: &ThreadDetail) -> QueueWorkflow {
    let active = detail.active_run();
    let turns = detail
        .provider_session()
        .and_then(|s| s.pointer("/capabilities/turns"))
        .cloned();
    let flag = |key: &str| {
        turns
            .as_ref()
            .and_then(|t| t.get(key))
            .and_then(Value::as_bool)
            == Some(true)
    };
    let can_steer = turns.is_some()
        && (flag("supportsActiveSteering")
            || (flag("supportsInterrupt") && flag("supportsSteeringByInterruptRestart")));
    let active_text = active
        .and_then(|run| run.user_message_id.as_deref())
        .and_then(|id| {
            detail
                .items
                .iter()
                .find(|i| i.kind == "user_message" && i.str("messageId") == Some(id))
        })
        .map(|i| i.text().trim().to_owned());
    let promote_skips_compaction = active_text.is_some_and(|t| t == "/compact" || t.starts_with("/compact "));
    let attempt = active.and_then(|r| r.raw.get("activeAttemptId")).and_then(Value::as_str);
    let steerable_turn = active.is_some_and(|r| r.status == "running")
        && attempt.is_some_and(|attempt| {
            detail.entities.provider_turns.iter().any(|turn| {
                turn.get("runAttemptId").and_then(Value::as_str) == Some(attempt)
                    && turn.get("status").and_then(Value::as_str) == Some("running")
            })
        });
    let stop_requested = active.is_some_and(|run| {
        detail
            .all_items()
            .any(|i| i.kind == "run_interrupt_request" && i.run_id.as_deref() == Some(run.id.as_str()))
    }) && !promote_skips_compaction;
    let archived = detail.thread.get("archivedAt").is_some_and(|v| !v.is_null())
        || detail.thread.get("deletedAt").is_some_and(|v| !v.is_null());
    QueueWorkflow {
        can_send_now: active.is_none() && !archived,
        can_promote: promote_skips_compaction
            || (active.is_some_and(|r| matches!(r.status.as_str(), "preparing" | "starting"))
                && (turns.is_none() || can_steer))
            || (steerable_turn && can_steer),
        promote_skips_compaction,
        stop_requested,
    }
}
