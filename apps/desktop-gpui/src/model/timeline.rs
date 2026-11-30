//! Timeline rows from a thread projection, after `apps/web/src/session-logic.ts`,
//! `apps/web/src/components/chat/MessagesTimeline.logic.ts` and
//! `packages/client-runtime/src/work-log/presentation.ts`.

use super::thread::{ThreadDetail, TurnItem};
use serde_json::Value;
use std::collections::HashSet;

/// Lucide icons the timeline draws; mapped to assets in the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkIcon {
    Read,
    Edit,
    Command,
    Web,
    CodeSearch,
    Tool,
    Mixed,
    Brain,
    Bot,
    Zap,
    Todo,
    Message,
    Alert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Action {
    Command,
    Edit,
    Read,
    Search,
    CodeSearch,
    ThreadCreate,
    Other,
    Update,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub item: usize,
    pub label: String,
    pub icon: WorkIcon,
    /// Command text, file list or reasoning shown when the entry expands.
    pub detail: Option<String>,
    pub failed: bool,
    pub in_progress: bool,
    pub at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    User {
        item: usize,
        agent: bool,
    },
    Assistant {
        item: usize,
        footer: bool,
    },
    Plan {
        item: usize,
    },
    /// A single entry: one tool call, a todo list, a notice or an error.
    Work(Entry),
    /// Several entries collapsed under a summary.
    WorkGroup {
        key: String,
        summary: String,
        icon: WorkIcon,
        at_ms: Option<i64>,
        expanded: bool,
        entries: Vec<Entry>,
    },
    WorkLive {
        label: String,
        thought: Option<String>,
        icon: WorkIcon,
    },
    /// A lifecycle row or request card; consecutive subagents of one provider turn share a
    /// row, `members` holding every one of them.
    Event {
        item: usize,
        members: Vec<usize>,
    },
    Approval {
        request_id: String,
    },
    WorkingFor {
        started_ms: Option<i64>,
    },
    Thinking {
        label: String,
    },
    TurnFold {
        run_id: String,
        label: String,
        expanded: bool,
        at_ms: Option<i64>,
        /// Anchors of the run's collapsed work groups, whose work loads when the fold opens.
        deferred: Vec<String>,
        /// Loading that work failed; the chat view sets it.
        work_error: bool,
    },
    /// `TimelineHistoryControl`: "Load earlier turns" above a bounded window, and why the last
    /// page failed. The chat view adds it; `build_rows` never does.
    History {
        loading: bool,
        error: Option<String>,
    },
    /// A side chat's "Context from · <parent>" divider, which leads its timeline. The chat view
    /// adds it; `build_rows` never does.
    ContextDivider,
    /// The end of the timeline (`TimelineListFooter`): what the thread does now and its queued
    /// messages. The chat view adds it, keyed by what it shows so a change re-measures it.
    Footer { key: u64 },
    /// `WorktreeSetupCard`, which the chat view places after the opening message.
    WorktreeSetup { key: u64 },
}

/// What the user expanded; everything else starts collapsed, like the web.
#[derive(Default, Clone)]
pub struct Expansion {
    pub folds: HashSet<String>,
    pub groups: HashSet<String>,
}

const EVENT_KINDS: &[&str] = &[
    "fork",
    "handoff",
    "run_interrupt_result",
    "secret_request",
    "feedback_request",
    "handoff_request",
    "link_request",
    "subagent",
];

/// `formatDuration` from `packages/shared/src/orchestrationTimingCopy.ts`.
pub fn format_duration(ms: i64) -> String {
    if ms < 0 {
        return "0ms".into();
    }
    if ms < 1_000 {
        return format!("{}ms", ms.max(1));
    }
    if ms < 10_000 {
        let tenths = (ms as f64 / 100.0).round() / 10.0;
        return format!("{tenths}s");
    }
    let total = (ms as f64 / 1000.0).round() as i64;
    if total < 60 {
        return format!("{total}s");
    }
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    match (h, m, s) {
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, s) if m > 0 => format!("{h}h {m}m {s}s"),
        (h, 0, s) if s > 0 => format!("{h}h {s}s"),
        (h, _, _) => format!("{h}h"),
    }
}

/// "Working for {n}s" switches to `formatDuration` at a minute.
pub fn format_elapsed(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format_duration(seconds * 1000)
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        one.replace("{n}", "1")
    } else {
        many.replace("{n}", &count.to_string())
    }
}

/// The first word of a shell command, unwrapped from `bash -lc '…'`, `env`, `sudo` and
/// `VAR=…` prefixes. A small subset of `commandProgramName`.
pub fn program_name(command: &str) -> Option<String> {
    let mut text = command.trim();
    for wrapper in [
        "/bin/bash -lc ",
        "bash -lc ",
        "/bin/zsh -lc ",
        "zsh -lc ",
        "sh -c ",
        "bash -c ",
    ] {
        if let Some(rest) = text.strip_prefix(wrapper) {
            text = rest.trim().trim_matches(|c| c == '\'' || c == '"');
        }
    }
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.peek() {
        if *word == "sudo"
            || *word == "env"
            || *word == "time"
            || *word == "exec"
            || word.contains('=') && !word.starts_with('-')
        {
            words.next();
        } else {
            break;
        }
    }
    let first = words.next()?;
    let name = first.rsplit('/').next().unwrap_or(first);
    let name = name.trim_matches(|c: char| c == '(' || c == '{' || c == '\'' || c == '"');
    (!name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.+".contains(c)))
    .then(|| name.to_owned())
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    line.trim_start_matches('#')
        .trim()
        .trim_matches('*')
        .trim()
        .to_owned()
}

/// `liveThoughtLine`: the first bold heading, else the first sentence.
fn thought_line(text: &str) -> String {
    if let Some(start) = text.find("**")
        && let Some(end) = text[start + 2..].find("**")
    {
        let heading = text[start + 2..start + 2 + end].trim();
        if !heading.is_empty() {
            return heading.to_owned();
        }
    }
    let line = first_line(text);
    match line.find(". ") {
        Some(index) => line[..=index].to_owned(),
        None => line,
    }
}

fn tool_name(item: &TurnItem) -> String {
    item.str("toolName")
        .or(item.str("title"))
        .unwrap_or("")
        .to_lowercase()
}

fn action(item: &TurnItem) -> Action {
    match item.kind.as_str() {
        "thread_created" => Action::ThreadCreate,
        "command_execution" => Action::Command,
        "file_change" => Action::Edit,
        "file_search" => Action::CodeSearch,
        "web_search" => Action::Search,
        "approval_request" if item.str("requestKind") == Some("file-read") => Action::Read,
        "approval_request" | "user_input_request" => Action::Update,
        "dynamic_tool" => {
            let name = tool_name(item);
            if name.starts_with("read") || name.contains("view") || name.contains("open") {
                Action::Read
            } else if name.starts_with("edit")
                || name.starts_with("write")
                || name.contains("patch")
            {
                Action::Edit
            } else if name.contains("grep")
                || name.contains("glob")
                || name.contains("search")
                || name.starts_with("ls")
            {
                if name.contains("web") {
                    Action::Search
                } else {
                    Action::CodeSearch
                }
            } else if name.starts_with("bash") || name.contains("exec") || name.contains("shell") {
                Action::Command
            } else {
                Action::Other
            }
        }
        _ => Action::Other,
    }
}

fn action_icon(action: Action) -> WorkIcon {
    match action {
        Action::Read => WorkIcon::Read,
        Action::Edit => WorkIcon::Edit,
        Action::Command => WorkIcon::Command,
        Action::Search => WorkIcon::Web,
        Action::CodeSearch => WorkIcon::CodeSearch,
        Action::ThreadCreate => WorkIcon::Bot,
        Action::Other => WorkIcon::Tool,
        Action::Update => WorkIcon::Mixed,
    }
}

fn action_label(action: Action, count: usize) -> String {
    match action {
        Action::Read => plural(count, "Read {n} file", "Read {n} files"),
        Action::Edit => plural(count, "Changed {n} file", "Changed {n} files"),
        Action::Command => plural(count, "Ran {n} command", "Ran {n} commands"),
        Action::Search => plural(
            count,
            "Searched the web {n} time",
            "Searched the web {n} times",
        ),
        Action::CodeSearch => plural(count, "Searched code {n} time", "Searched code {n} times"),
        Action::ThreadCreate => plural(count, "Created {n} thread", "Created {n} threads"),
        Action::Other => plural(count, "Used {n} tool", "Used {n} tools"),
        Action::Update => plural(count, "Received {n} update", "Received {n} updates"),
    }
}

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn join_clauses(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// `toolGroupSummary`: up to two action buckets, commands and edits first.
fn group_summary(items: &[&TurnItem]) -> (String, WorkIcon) {
    let tools: Vec<&&TurnItem> = items.iter().filter(|i| i.kind != "reasoning").collect();
    if tools.is_empty() {
        let label = if items.len() <= 1 {
            "Thought".to_owned()
        } else {
            format!("Thought (×{})", items.len())
        };
        return (label, WorkIcon::Brain);
    }
    let mut counts: Vec<(Action, usize)> = Vec::new();
    for item in &tools {
        let action = action(item);
        match counts.iter_mut().find(|(a, _)| *a == action) {
            Some((_, count)) => *count += 1,
            None => counts.push((action, 1)),
        }
    }
    counts.sort_by_key(|(action, _)| match action {
        Action::Command => 0,
        Action::Edit => 1,
        _ => 2,
    });
    let icon = if counts.len() == 1 {
        action_icon(counts[0].0)
    } else {
        WorkIcon::Mixed
    };
    let mut clauses: Vec<String> = counts
        .iter()
        .take(2)
        .map(|(action, count)| action_label(*action, *count))
        .collect();
    let others: usize = counts.iter().skip(2).map(|(_, count)| count).sum();
    if others > 0 {
        clauses.push(plural(
            others,
            "Performed {n} other action",
            "Performed {n} other actions",
        ));
    }
    let clauses: Vec<String> = clauses
        .iter()
        .enumerate()
        .map(|(i, c)| {
            if i == 0 {
                c.clone()
            } else {
                lowercase_first(c)
            }
        })
        .collect();
    (join_clauses(&clauses), icon)
}

fn todo_label(item: &TurnItem) -> String {
    let steps = item
        .raw
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    fn status(step: &Value) -> &str {
        step.get("status").and_then(Value::as_str).unwrap_or("")
    }
    let done = steps.iter().filter(|s| status(s) == "completed").count();
    let current = steps
        .iter()
        .find(|s| status(s) == "running")
        .or_else(|| steps.iter().find(|s| status(s) == "pending"))
        .and_then(|s| s.get("text").and_then(Value::as_str));
    match current {
        Some(current) => format!("Tasks {done}/{} · {current}", steps.len()),
        None => format!("Tasks {done}/{}", steps.len()),
    }
}

fn todo_detail(item: &TurnItem) -> String {
    item.raw
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .map(|s| {
                    let mark = match s.get("status").and_then(Value::as_str) {
                        Some("completed") => "✓ ",
                        Some("running") => "◉ ",
                        _ => "○ ",
                    };
                    format!(
                        "{mark}{}",
                        s.get("text").and_then(Value::as_str).unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// `workEntryDisplayLabel` defaults; a non-empty `title` overrides most of them.
fn entry_for(index: usize, item: &TurnItem, live: bool) -> Entry {
    let title = item.str("title").filter(|t| !t.trim().is_empty());
    let failed = item.status == "failed"
        || item
            .raw
            .get("outputIndicatesFailure")
            .and_then(Value::as_bool)
            == Some(true)
        || item
            .raw
            .get("exitCode")
            .and_then(Value::as_i64)
            .is_some_and(|c| c != 0);
    let in_progress = item.in_progress() && live;
    let (label, icon, detail) = match item.kind.as_str() {
        "reasoning" => {
            let text = item.text();
            let label = first_line(text);
            let label = if label.is_empty() {
                if in_progress { "Thinking" } else { "Thought" }.to_owned()
            } else {
                label
            };
            (label, WorkIcon::Brain, Some(text.to_owned()))
        }
        "command_execution" => {
            let input = item.str("input").unwrap_or("");
            let label = match (title, program_name(input)) {
                (_, Some(program)) if in_progress => format!("Running {program}"),
                (_, Some(program)) if failed => format!("Failed {program}"),
                (Some(title), _) => title.to_owned(),
                (None, Some(program)) => format!("Ran {program}"),
                (None, None) if in_progress => "Running command".into(),
                (None, None) => "Ran command".into(),
            };
            let output = item.str("output").unwrap_or("");
            let detail = if output.is_empty() {
                format!("$ {input}")
            } else {
                format!("$ {input}\n{output}")
            };
            (label, WorkIcon::Command, Some(detail))
        }
        "file_change" => {
            let changes = item
                .raw
                .get("changes")
                .and_then(Value::as_array)
                .map(|c| c.len())
                .unwrap_or(0);
            let label = match (title, item.str("fileName")) {
                (Some(title), _) if changes <= 1 => title.to_owned(),
                _ if changes > 1 => format!("Changed {changes} files"),
                (_, Some(name)) => format!("Changed {name}"),
                (Some(title), None) => title.to_owned(),
                (None, None) => "Changed files".into(),
            };
            let detail = item.str("diffStr").map(str::to_owned);
            (label, WorkIcon::Edit, detail)
        }
        "file_search" => (
            title.unwrap_or("Searched files").to_owned(),
            WorkIcon::CodeSearch,
            item.str("pattern").map(str::to_owned),
        ),
        "web_search" => (
            title.unwrap_or("Searched the web").to_owned(),
            WorkIcon::Web,
            item.raw.get("patterns").and_then(Value::as_array).map(|p| {
                p.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            }),
        ),
        "dynamic_tool" => {
            let label = title
                .or(item.str("toolName"))
                .unwrap_or("Tool call")
                .to_owned();
            let input = item.raw.get("input").map(|v| match v {
                Value::String(s) => s.clone(),
                other => serde_json::to_string_pretty(other).unwrap_or_default(),
            });
            (label, action_icon(action(item)), input)
        }
        "todo_list" => (todo_label(item), WorkIcon::Todo, Some(todo_detail(item))),
        "approval_request" => (
            title.unwrap_or("Approval requested").to_owned(),
            WorkIcon::Message,
            item.str("prompt").map(str::to_owned),
        ),
        "user_input_request" => {
            let answered = item.raw.get("questionAnswer").is_some() || item.status == "completed";
            (
                if answered {
                    "Answered questions"
                } else {
                    "Input requested"
                }
                .to_owned(),
                WorkIcon::Message,
                None,
            )
        }
        "system_notice" => {
            let level = item.str("level");
            (
                item.str("message").or(title).unwrap_or("Notice").to_owned(),
                if level == Some("info") {
                    WorkIcon::Zap
                } else {
                    WorkIcon::Alert
                },
                None,
            )
        }
        "error" => {
            let class = item.raw.pointer("/failure/class").and_then(Value::as_str);
            let usage = class == Some("usage_limit");
            let message = item
                .raw
                .pointer("/failure/message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            // `providerErrorPresentation`.
            let (label, detail) = match item.raw.get("retry") {
                None => (
                    if usage {
                        "Usage limit reached".to_owned()
                    } else {
                        title.unwrap_or("Provider error").trim().to_owned()
                    },
                    message,
                ),
                Some(retry) => {
                    let attempt = retry.get("attempt").and_then(Value::as_i64).unwrap_or(1);
                    let progress = match retry.get("maxAttempts").and_then(Value::as_i64) {
                        Some(max) => format!("{attempt}/{max}"),
                        None => attempt.to_string(),
                    };
                    let label = match item.status.as_str() {
                        "running" => format!("Retrying provider ({progress})"),
                        "completed" => format!("Provider recovered ({progress} retries)"),
                        "failed" if usage => format!("Usage limit reached after {progress} retries"),
                        "failed" => format!("Provider error after {progress} retries"),
                        _ => format!("Provider retry stopped ({progress})"),
                    };
                    let delay = retry
                        .get("retryDelayMs")
                        .and_then(Value::as_i64)
                        .filter(|d| item.status == "running" && *d > 0)
                        .map(|d| {
                            if d < 1_000 {
                                format!(" Retrying in {d}ms.")
                            } else {
                                let seconds = format!("{:.1}", d as f64 / 1_000.);
                                format!(" Retrying in {}s.", seconds.trim_end_matches(".0"))
                            }
                        })
                        .unwrap_or_default();
                    (label, format!("{message}{delay}"))
                }
            };
            (label, WorkIcon::Alert, Some(detail))
        }
        "compaction" => (
            title.unwrap_or("Compacted context").to_owned(),
            WorkIcon::Zap,
            item.str("summary").map(str::to_owned),
        ),
        "notification" => (
            item.str("summary").or(title).unwrap_or("Update").to_owned(),
            WorkIcon::Bot,
            item.str("detail").map(str::to_owned),
        ),
        "thread_created" => ("Created thread".into(), WorkIcon::Bot, None),
        _ => (
            title.unwrap_or("Tool call").to_owned(),
            WorkIcon::Tool,
            None,
        ),
    };
    Entry {
        item: index,
        label,
        icon,
        detail: detail.filter(|d| !d.trim().is_empty()),
        failed,
        in_progress,
        at_ms: item.started_ms(),
    }
}

/// Consecutive subagents of one run's provider turn.
fn same_subagent_batch(a: &TurnItem, b: &TurnItem) -> bool {
    a.kind == "subagent"
        && b.kind == "subagent"
        && a.run_id == b.run_id
        && a.str("providerTurnId") == b.str("providerTurnId")
}

/// `liveSubagentCardEntryIds`: children can outlive their launching turn, so a batch with a live
/// subagent stays out of the fold.
fn live_subagent_cards(items: &[(usize, &TurnItem)]) -> HashSet<usize> {
    let mut visible = HashSet::new();
    let mut batch: Vec<(usize, &TurnItem)> = Vec::new();
    let mut flush = |batch: &mut Vec<(usize, &TurnItem)>| {
        if batch.iter().any(|(_, item)| item.in_progress()) {
            visible.extend(batch.iter().map(|(index, _)| *index));
        }
        batch.clear();
    };
    for (index, item) in items {
        if item.kind != "subagent" {
            flush(&mut batch);
            continue;
        }
        if batch.last().is_some_and(|(_, previous)| !same_subagent_batch(previous, item)) {
            flush(&mut batch);
        }
        batch.push((*index, item));
    }
    flush(&mut batch);
    visible
}

/// Kinds that never join a group (`MessagesTimeline.logic.ts` grouping breaks).
fn stands_alone(item: &TurnItem) -> bool {
    matches!(
        item.kind.as_str(),
        "compaction" | "system_notice" | "notification" | "todo_list" | "user_input_request"
    ) || (item.kind == "error" && item.raw.get("retry").is_none())
        || (item.kind == "approval_request" && item.in_progress())
}

fn is_workspace_preparation(item: &TurnItem) -> bool {
    // A collapsed work group's anchor stays: it stands for the work behind it.
    if item.raw.get("deferredWork").is_some() {
        return false;
    }
    (item.kind == "command_execution" && item.str("input") == Some("Preparing workspace"))
        || (item.kind == "error"
            && item.status == "cancelled"
            && item
                .raw
                .pointer("/failure/code")
                .and_then(Value::as_str)
                .is_some_and(|c| c.contains("workspace")))
}

struct Pending {
    run: Option<String>,
    items: Vec<usize>,
}

/// Builds the visible rows. `now_ms` only feeds labels that read the clock.
pub fn build_rows(detail: &ThreadDetail, expansion: &Expansion) -> Vec<Row> {
    let active_run = detail.active_run().map(|r| r.id.clone());
    let items: Vec<(usize, &TurnItem)> = detail
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            detail.visible(item) && item.kind != "checkpoint" && !is_workspace_preparation(item)
        })
        .collect();

    // A settled run folds behind "Worked for …" (`buildTurnFolds`).
    let streaming = items.iter().any(|(_, i)| i.streaming());
    let foldable = |run_id: &str| {
        detail.run(run_id).is_some_and(|run| {
            matches!(run.status.as_str(), "completed" | "cancelled") && !streaming
        })
    };
    let final_assistant: HashSet<usize> = {
        let mut last: std::collections::HashMap<&str, usize> = Default::default();
        for (index, item) in &items {
            if item.kind == "assistant_message"
                && let Some(run) = item.run_id.as_deref()
            {
                last.insert(run, *index);
            }
        }
        last.into_values().collect()
    };

    let live_subagents = live_subagent_cards(&items);
    let mut rows = Vec::new();
    let mut folded_runs: HashSet<String> = HashSet::new();
    let mut pending = Pending {
        run: None,
        items: Vec::new(),
    };

    let flush = |pending: &mut Pending, rows: &mut Vec<Row>| {
        if pending.items.is_empty() {
            return;
        }
        let run_live = pending.run.is_some() && pending.run == active_run;
        let group: Vec<(usize, &TurnItem)> = pending
            .items
            .drain(..)
            .map(|i| (i, &detail.items[i]))
            .filter(|(_, item)| {
                if item.kind == "reasoning" {
                    !item.text().trim().is_empty()
                } else {
                    !item.in_progress() || run_live
                }
            })
            .collect();
        if group.is_empty() {
            return;
        }
        let live_entry = group
            .iter()
            .rev()
            .find(|(_, item)| item.in_progress() && item.kind != "reasoning");
        if run_live && (live_entry.is_some() || group.iter().any(|(_, i)| i.in_progress())) {
            let thought = group
                .iter()
                .rev()
                .find(|(_, item)| item.kind == "reasoning")
                .map(|(_, item)| thought_line(item.text()))
                .filter(|t| !t.is_empty());
            let (label, icon) = match live_entry {
                Some((index, item)) => {
                    let entry = entry_for(*index, item, true);
                    (entry.label, entry.icon)
                }
                None => ("Thinking".to_owned(), WorkIcon::Brain),
            };
            rows.push(Row::WorkLive {
                label,
                thought: if live_entry.is_some() { thought } else { None },
                icon,
            });
            return;
        }
        let tools: Vec<&(usize, &TurnItem)> = group
            .iter()
            .filter(|(_, i)| i.kind != "reasoning")
            .collect();
        if group.len() == 1 || (tools.len() == 1 && group.len() == 1) {
            let (index, item) = group[0];
            rows.push(Row::Work(entry_for(index, item, run_live)));
            return;
        }
        let key = group[0].1.id.clone();
        let refs: Vec<&TurnItem> = group.iter().map(|(_, i)| *i).collect();
        let (summary, icon) = group_summary(&refs);
        rows.push(Row::WorkGroup {
            expanded: expansion.groups.contains(&key),
            key,
            summary,
            icon,
            at_ms: group.last().and_then(|(_, i)| i.updated_ms()),
            entries: group
                .iter()
                .map(|(index, item)| entry_for(*index, item, run_live))
                .collect(),
        });
    };

    for (index, item) in &items {
        let run_id = item.run_id.clone();
        let folded = run_id
            .as_deref()
            .is_some_and(|run| foldable(run) && !expansion.folds.contains(run));
        // The fold row goes right after the run's opening user message.
        if item.kind != "user_message"
            && let Some(run) = run_id.as_deref()
            && foldable(run)
            && !folded_runs.contains(run)
        {
            flush(&mut pending, &mut rows);
            folded_runs.insert(run.to_owned());
            let run_data = detail.run(run).expect("foldable runs exist");
            let label = match (run_data.started_ms(), run_data.completed_ms()) {
                (Some(start), Some(end)) => format!("Worked for {}", format_duration(end - start)),
                _ => "Worked".to_owned(),
            };
            rows.push(Row::TurnFold {
                run_id: run.to_owned(),
                label,
                expanded: !folded,
                at_ms: run_data.completed_ms(),
                deferred: items
                    .iter()
                    .filter(|(_, i)| {
                        i.run_id.as_deref() == Some(run) && i.raw.get("deferredWork").is_some()
                    })
                    .map(|(_, i)| i.id.clone())
                    .collect(),
                work_error: false,
            });
        }
        let keep_when_folded = matches!(
            item.kind.as_str(),
            "user_message"
                | "system_notice"
                | "notification"
                | "compaction"
                | "run_interrupt_result"
                | "handoff"
        ) || final_assistant.contains(index)
            || live_subagents.contains(index)
            || (item.kind == "approval_request" && item.in_progress())
            || (item.kind == "error" && item.raw.get("retry").is_none());
        if folded && !keep_when_folded {
            continue;
        }
        match item.kind.as_str() {
            "user_message" => {
                flush(&mut pending, &mut rows);
                let agent = item.str("createdBy").is_some_and(|by| by != "user");
                rows.push(Row::User {
                    item: *index,
                    agent,
                });
                if run_id.is_some()
                    && run_id == active_run
                    && item.str("inputIntent") != Some("steer")
                {
                    rows.push(Row::WorkingFor {
                        started_ms: detail.active_run().and_then(|r| r.work_started_ms()),
                    });
                }
            }
            "assistant_message" => {
                flush(&mut pending, &mut rows);
                let settled = run_id
                    .as_deref()
                    .is_none_or(|run| Some(run) != active_run.as_deref());
                rows.push(Row::Assistant {
                    item: *index,
                    footer: settled && final_assistant.contains(index) && !item.streaming(),
                });
            }
            "proposed_plan" => {
                flush(&mut pending, &mut rows);
                rows.push(Row::Plan { item: *index });
            }
            // A Stop in progress shows at the timeline's end, not as a row.
            "run_interrupt_request" => {}
            kind if EVENT_KINDS.contains(&kind) => {
                flush(&mut pending, &mut rows);
                // Subagents one provider turn started share a row (`V2SubagentGroup`).
                if kind == "subagent"
                    && let Some(Row::Event { item: first, members }) = rows.last_mut()
                    && same_subagent_batch(&detail.items[*first], item)
                {
                    if members.is_empty() {
                        members.push(*first);
                    }
                    members.push(*index);
                    continue;
                }
                rows.push(Row::Event {
                    item: *index,
                    members: Vec::new(),
                });
            }
            "approval_request" if item.in_progress() => {
                flush(&mut pending, &mut rows);
                if let Some(request) = item.str("requestId") {
                    rows.push(Row::Approval {
                        request_id: request.to_owned(),
                    });
                }
            }
            // Pending questions render in the composer drawer instead.
            "user_input_request" if item.in_progress() => {}
            _ if stands_alone(item) => {
                flush(&mut pending, &mut rows);
                let run_live = run_id.is_some() && run_id == active_run;
                rows.push(Row::Work(entry_for(*index, item, run_live)));
            }
            _ => {
                if pending.run != run_id {
                    flush(&mut pending, &mut rows);
                    pending.run = run_id;
                }
                pending.items.push(*index);
            }
        }
    }
    flush(&mut pending, &mut rows);

    // "Thinking" sits at the bottom while the run works and nothing else shows progress.
    if active_run.is_some()
        && !rows
            .iter()
            .any(|r| matches!(r, Row::WorkLive { .. } | Row::Approval { .. }))
        && !items.iter().any(|(_, i)| i.streaming())
        && detail.pending_requests().is_empty()
    {
        let latest_reasoning = items
            .iter()
            .rev()
            .take_while(|(_, i)| i.run_id == active_run)
            .find(|(_, i)| i.kind == "reasoning" && i.in_progress())
            .map(|(_, i)| thought_line(i.text()))
            .filter(|t| !t.is_empty());
        rows.push(Row::Thinking {
            label: latest_reasoning.unwrap_or_else(|| "Thinking".into()),
        });
    }
    rows
}

/// `formatDayAwareTimestamp` with the locale format: the time today, "yesterday at" the time,
/// else the numeric date (with the year when it differs) before the time.
pub fn day_aware_time(ms: i64, now_ms: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let (Some(at), Some(now)) = (
        Local.timestamp_millis_opt(ms).single(),
        Local.timestamp_millis_opt(now_ms).single(),
    ) else {
        return String::new();
    };
    let time = at.format("%-I:%M %p").to_string();
    let days = (now.date_naive() - at.date_naive()).num_days();
    if days <= 0 {
        time
    } else if days == 1 {
        format!("yesterday at {time}")
    } else if at.year() == now.year() {
        format!("{} {time}", at.format("%-m/%-d"))
    } else {
        format!("{} {time}", at.format("%-m/%-d/%Y"))
    }
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod day_aware_tests {
    use super::day_aware_time;
    use chrono::{Local, TimeZone};

    fn ms(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp_millis()
    }

    #[test]
    fn labels_follow_the_web() {
        let now = ms(2026, 11, 30, 10, 0);
        assert_eq!(day_aware_time(ms(2026, 11, 30, 9, 5), now), "9:05 AM");
        assert_eq!(day_aware_time(ms(2026, 11, 29, 16, 32), now), "yesterday at 4:32 PM");
        assert_eq!(day_aware_time(ms(2026, 11, 2, 16, 32), now), "11/2 4:32 PM");
        assert_eq!(day_aware_time(ms(2025, 12, 31, 8, 0), now), "12/31/2025 8:00 AM");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, kind: &str, ordinal: i64, extra: Value) -> Value {
        let mut base = json!({"id": id, "type": kind, "ordinal": ordinal, "status": "completed", "runId": "r1", "updatedAt": "2026-01-01T00:00:00Z", "startedAt": "2026-01-01T00:00:00Z"});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    fn detail(items: Vec<Value>, run_status: &str) -> ThreadDetail {
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
            "thread": {"id": "t", "runtimeMode": "full-access"},
            "visibleTurnItems": items.into_iter().map(|item| json!({"visibility": "local", "item": item})).collect::<Vec<_>>(),
            "runs": [{"id": "r1", "status": run_status, "ordinal": 1, "startedAt": "2026-01-01T00:00:00Z", "completedAt": "2026-01-01T00:00:05.100Z"}],
            "runtimeRequests": [],
        }}));
        detail
    }

    fn showcase() -> Vec<Value> {
        vec![
            item(
                "u",
                "user_message",
                1,
                json!({"text": "go", "createdBy": "user"}),
            ),
            item(
                "prep",
                "command_execution",
                2,
                json!({"input": "Preparing workspace", "title": "Workspace ready"}),
            ),
            item("think", "reasoning", 3, json!({"text": "Plan the work."})),
            item(
                "todo",
                "todo_list",
                4,
                json!({"steps": [{"id": "1", "text": "Read", "status": "completed"}, {"id": "2", "text": "Edit", "status": "running"}]}),
            ),
            item(
                "read",
                "dynamic_tool",
                5,
                json!({"toolName": "Read", "title": "Read math.ts"}),
            ),
            item(
                "a1",
                "assistant_message",
                6,
                json!({"text": "I will add clamp."}),
            ),
            item("edit", "file_change", 7, json!({"fileName": "math.ts"})),
            item(
                "test",
                "command_execution",
                8,
                json!({"input": "npm test", "exitCode": 0}),
            ),
            item("a2", "assistant_message", 9, json!({"text": "## Done"})),
            item("cp", "checkpoint", 10, json!({})),
        ]
    }

    #[test]
    fn settled_run_folds_to_its_final_reply() {
        let detail = detail(showcase(), "completed");
        let rows = build_rows(&detail, &Expansion::default());
        assert_eq!(rows.len(), 3, "{rows:#?}");
        assert!(matches!(rows[0], Row::User { agent: false, .. }));
        assert!(
            matches!(&rows[1], Row::TurnFold { label, expanded: false, .. } if label == "Worked for 5.1s")
        );
        assert!(matches!(rows[2], Row::Assistant { footer: true, .. }));
    }

    #[test]
    fn expanded_fold_groups_work_between_messages() {
        let detail = detail(showcase(), "completed");
        let mut expansion = Expansion::default();
        expansion.folds.insert("r1".into());
        let rows = build_rows(&detail, &expansion);
        let summary: Vec<String> = rows
            .iter()
            .map(|r| match r {
                Row::User { .. } => "user".into(),
                Row::TurnFold { .. } => "fold".into(),
                Row::Assistant { footer, .. } => format!("assistant footer={footer}"),
                Row::Work(entry) => format!("work {}", entry.label),
                Row::WorkGroup { summary, .. } => format!("group {summary}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            summary,
            [
                "user",
                "fold",
                "work Plan the work.",
                "work Tasks 1/2 · Edit",
                "work Read math.ts",
                "assistant footer=false",
                "group Ran 1 command and changed 1 file",
                "assistant footer=true",
            ]
        );
    }

    #[test]
    fn live_run_shows_working_and_live_tool() {
        let mut items = showcase();
        items.truncate(4);
        items.push(item(
            "cmd",
            "command_execution",
            5,
            json!({"input": "bash -lc 'cargo test'", "status": "running"}),
        ));
        let detail = detail(items, "running");
        let rows = build_rows(&detail, &Expansion::default());
        assert!(matches!(
            rows[1],
            Row::WorkingFor {
                started_ms: Some(_)
            }
        ));
        assert!(
            rows.iter()
                .any(|r| matches!(r, Row::WorkLive { label, .. } if label == "Running cargo"))
        );
        assert!(!rows.iter().any(|r| matches!(r, Row::TurnFold { .. })));
    }

    #[test]
    fn thinking_row_when_nothing_is_live() {
        let detail = detail(
            vec![item(
                "u",
                "user_message",
                1,
                json!({"text": "go", "createdBy": "user"}),
            )],
            "running",
        );
        let rows = build_rows(&detail, &Expansion::default());
        assert!(matches!(rows.last(), Some(Row::Thinking { label }) if label == "Thinking"));
    }

    #[test]
    fn agent_messages_are_marked() {
        let detail = detail(
            vec![item(
                "u",
                "user_message",
                1,
                json!({"text": "go", "createdBy": "agent"}),
            )],
            "completed",
        );
        let rows = build_rows(&detail, &Expansion::default());
        assert!(matches!(rows[0], Row::User { agent: true, .. }));
    }

    #[test]
    fn durations_match_web_copy() {
        assert_eq!(format_duration(450), "450ms");
        assert_eq!(format_duration(5_100), "5.1s");
        assert_eq!(format_duration(42_000), "42s");
        assert_eq!(format_duration(135_000), "2m 15s");
        assert_eq!(format_duration(3_600_000), "1h");
        assert_eq!(format_duration(3_661_000), "1h 1m 1s");
        assert_eq!(format_elapsed(59_900), "59s");
    }

    #[test]
    fn program_names() {
        assert_eq!(
            program_name("bash -lc 'cargo test'").as_deref(),
            Some("cargo")
        );
        assert_eq!(
            program_name("FOO=1 sudo /usr/bin/npm run x").as_deref(),
            Some("npm")
        );
        assert_eq!(program_name("").as_deref(), None);
    }

    #[test]
    fn summaries_join_buckets() {
        let detail = detail(
            vec![
                item("a", "command_execution", 1, json!({"input": "ls"})),
                item("b", "command_execution", 2, json!({"input": "ls"})),
                item("c", "dynamic_tool", 3, json!({"toolName": "Read"})),
                item("d", "web_search", 4, json!({})),
            ],
            "running",
        );
        let refs: Vec<&TurnItem> = detail.items.iter().collect();
        assert_eq!(
            group_summary(&refs).0,
            "Ran 2 commands, read 1 file, and performed 1 other action"
        );
    }

    #[test]
    fn subagents_of_one_turn_share_a_row_and_stops_draw_none() {
        let mut items = showcase();
        items.truncate(1);
        items.push(item("s1", "subagent", 2, json!({"providerTurnId": "pt", "subagentId": "a"})));
        items.push(item("s2", "subagent", 3, json!({"providerTurnId": "pt", "subagentId": "b"})));
        items.push(item("stop", "run_interrupt_request", 4, json!({"message": "stop"})));
        items.push(item("done", "run_interrupt_result", 5, json!({"message": "Stopped by user"})));
        let detail = detail(items, "completed");
        let mut expansion = Expansion::default();
        expansion.folds.insert("r1".into());
        let rows = build_rows(&detail, &expansion);
        let events: Vec<&Row> = rows.iter().filter(|r| matches!(r, Row::Event { .. })).collect();
        assert_eq!(events.len(), 2, "{rows:#?}");
        assert!(matches!(events[0], Row::Event { members, .. } if members.len() == 2));
        // Folded, the turn keeps only what stays outside it: the stop's result.
        let folded = build_rows(&detail, &Expansion::default());
        assert!(folded.iter().any(|r| matches!(r, Row::Event { item, .. } if detail.items[*item].kind == "run_interrupt_result")));
        assert!(!folded.iter().any(|r| matches!(r, Row::Event { item, .. } if detail.items[*item].kind == "subagent")));
    }
}
