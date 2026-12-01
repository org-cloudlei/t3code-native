//! `scheduledTasksSettings.logic.ts` with the client-runtime helpers it leans on
//! (`scheduled-task-webhook`, `scheduled-task-time-zone`, `scheduled-task-worktree`,
//! `webhook-address`): the editor's draft, how it becomes a schedule, and the labels rows show.

use crate::i18n::intl::{self, TimestampFormat, sunday_based};
use crate::i18n::{t, t_ctx, t_with};
use crate::model::str_field;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

pub const MIN_INTERVAL_MS: i64 = 60_000;
pub const MAX_DELIVERY_AGE_MINUTES: i64 = 24 * 60;
pub const MAX_FILTERS: usize = 16;
pub const DEFAULT_WEBHOOK_PROMPT: &str = "Handle this webhook:\n{{body}}";
pub const SIGNATURE_HEADER: &str = "x-hub-signature-256";
pub const SIGNATURE_PREFIX: &str = "sha256=";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleMode {
    Fixed,
    Once,
    Interval,
    Webhook,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceMode {
    Root,
    Worktree,
    ExistingWorktree,
}

impl WorkspaceMode {
    pub fn parse(value: &str) -> Self {
        match value {
            "root" => Self::Root,
            "existing_worktree" => Self::ExistingWorktree,
            _ => Self::Worktree,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Worktree => "worktree",
            Self::ExistingWorktree => "existing_worktree",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Worktree => "Create a new worktree",
            Self::Root => "Use the project checkout",
            Self::ExistingWorktree => "Use a specific checkout",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadMode {
    NewThread,
    Continue,
    FreshSession,
}

impl ThreadMode {
    pub const ALL: [ThreadMode; 3] = [Self::NewThread, Self::Continue, Self::FreshSession];

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "new_thread" => Some(Self::NewThread),
            "continue" => Some(Self::Continue),
            "fresh_session" => Some(Self::FreshSession),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NewThread => "new_thread",
            Self::Continue => "continue",
            Self::FreshSession => "fresh_session",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NewThread => "New thread each run",
            Self::Continue => "One thread, continuing the conversation",
            Self::FreshSession => "One thread, fresh session each run",
        }
    }
}

/// `scheduledTaskThreadMode`: servers before thread modes omit it.
pub fn task_thread_mode(task: &Value) -> ThreadMode {
    str_field(task, "threadMode")
        .and_then(ThreadMode::parse)
        .unwrap_or(if str_field(task, "threadId").is_none() {
            ThreadMode::NewThread
        } else {
            ThreadMode::Continue
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterOp {
    Equals,
    NotEquals,
    In,
    StartsWith,
    Exists,
}

impl FilterOp {
    pub const ALL: [FilterOp; 5] = [
        Self::Equals,
        Self::NotEquals,
        Self::In,
        Self::StartsWith,
        Self::Exists,
    ];

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.as_str() == value)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equals => "equals",
            Self::NotEquals => "notEquals",
            Self::In => "in",
            Self::StartsWith => "startsWith",
            Self::Exists => "exists",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Equals => "equals",
            Self::NotEquals => "does not equal",
            Self::In => "is one of",
            Self::StartsWith => "starts with",
            Self::Exists => "exists",
        }
    }
}

/// One editable filter row; `id` is the row's identity in the form, never sent.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterDraft {
    pub id: u64,
    pub path: String,
    pub op: FilterOp,
    pub value: String,
}

static NEXT_FILTER_ID: AtomicU64 = AtomicU64::new(0);

pub fn empty_filter() -> FilterDraft {
    FilterDraft {
        id: NEXT_FILTER_ID.fetch_add(1, Ordering::Relaxed) + 1,
        path: String::new(),
        op: FilterOp::Equals,
        value: String::new(),
    }
}

/// `webhookFilterDrafts`.
pub fn filter_drafts(filters: Option<&Value>) -> Vec<FilterDraft> {
    filters
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|filter| {
            let op = FilterOp::parse(str_field(filter, "op")?)?;
            let value = match op {
                FilterOp::Exists => String::new(),
                FilterOp::In => filter
                    .get("value")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default(),
                _ => str_field(filter, "value").unwrap_or_default().to_owned(),
            };
            Some(FilterDraft {
                path: str_field(filter, "path").unwrap_or_default().to_owned(),
                op,
                value,
                ..empty_filter()
            })
        })
        .collect()
}

fn valid_filter_path(path: &str) -> bool {
    ["body", "headers", "query"].iter().any(|root| {
        path.strip_prefix(root)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// `parseWebhookFilterDrafts`: each row checked as the server's schema would.
pub fn parse_filters(drafts: &[FilterDraft]) -> Result<Vec<Value>, String> {
    if drafts.len() > MAX_FILTERS {
        return Err(t_with("Use at most {max} filters.", &[("max", &MAX_FILTERS.to_string())]));
    }
    drafts
        .iter()
        .enumerate()
        .map(|(index, draft)| {
            let number = index + 1;
            let path = draft.path.trim();
            let path_ok = !path.is_empty() && valid_filter_path(path);
            match draft.op {
                FilterOp::Exists if path_ok => Ok(json!({"path": path, "op": "exists"})),
                FilterOp::Exists => Err(t_with(
                    "Filter {number} needs a path under body, headers or query.",
                    &[("number", &number.to_string())],
                )),
                FilterOp::In => {
                    let values: Vec<&str> = draft
                        .value
                        .split(',')
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .collect();
                    if path_ok && !values.is_empty() {
                        Ok(json!({"path": path, "op": "in", "value": values}))
                    } else {
                        Err(t_with(
                            "Filter {number} needs a path under body, headers or query, and at least one value.",
                            &[("number", &number.to_string())],
                        ))
                    }
                }
                op if path_ok => Ok(json!({"path": path, "op": op.as_str(), "value": draft.value})),
                _ => Err(t_with(
                    "Filter {number} needs a path under body, headers or query, and a value.",
                    &[("number", &number.to_string())],
                )),
            }
        })
        .collect()
}

/// `webhookFilterDraftsChanged`.
pub fn filters_changed(saved: &[FilterDraft], current: &[FilterDraft]) -> bool {
    saved.len() != current.len()
        || saved.iter().zip(current).any(|(saved, current)| {
            saved.path != current.path
                || saved.op != current.op
                || (saved.op != FilterOp::Exists && saved.value != current.value)
        })
}

/// `parseMaxDeliveryAge`: `Ok(None)` is no limit, `Err` a value that blocks saving.
pub fn parse_max_delivery_age(value: &str) -> Result<Option<i64>, ()> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let minutes = js_number(value);
    if minutes.fract() == 0. && minutes > 0. && minutes <= MAX_DELIVERY_AGE_MINUTES as f64 {
        Ok(Some(minutes as i64))
    } else {
        Err(())
    }
}

/// `Number(text)` for the forms' numeric fields: blank is 0, anything unparsable NaN.
fn js_number(text: &str) -> f64 {
    let text = text.trim();
    if text.is_empty() {
        return 0.;
    }
    text.parse::<f64>()
        .ok()
        .filter(|_| !text.eq_ignore_ascii_case("nan") && !text.contains("inf"))
        .unwrap_or(f64::NAN)
}

/// `isWebhookDedupeTemplate`: at least one `{{body.x}}`, `{{headers.x}}`, `{{query.x}}` or
/// `{{request}}`, and no other braces.
pub fn is_dedupe_template(template: &str) -> bool {
    let mut remainder = String::new();
    let mut matches = 0;
    let mut index = 0;
    while index < template.len() {
        if let Some(end) = placeholder_at(template, index) {
            matches += 1;
            index = end;
            continue;
        }
        let next = template[index..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(1);
        remainder.push_str(&template[index..index + next]);
        index += next;
    }
    matches > 0 && !remainder.contains("{{") && !remainder.contains("}}")
}

/// The end of a placeholder starting at `start`, as the contract's pattern matches one.
fn placeholder_at(text: &str, start: usize) -> Option<usize> {
    let rest = text[start..].strip_prefix("{{")?;
    let skip_ws = |s: &str| s.trim_start_matches(char::is_whitespace).len();
    let mut cursor = text.len() - skip_ws(rest);
    let body = &text[cursor..];
    if let Some(root) = ["body", "headers", "query"]
        .iter()
        .find(|root| body.starts_with(**root))
    {
        cursor += root.len();
        while let Some(segment) = text[cursor..].strip_prefix('.') {
            let len = segment
                .find(|c: char| c == '{' || c == '}' || c == '.' || c.is_whitespace())
                .unwrap_or(segment.len());
            if len == 0 {
                break;
            }
            cursor += 1 + len;
        }
    } else if body.starts_with("request") {
        cursor += "request".len();
    } else {
        return None;
    }
    cursor = text.len() - skip_ws(&text[cursor..]);
    text[cursor..].starts_with("}}").then_some(cursor + 2)
}

/// `DraftState`.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub editing_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub schedule_mode: ScheduleMode,
    pub interval_minutes: String,
    pub time_of_day: String,
    /// A `datetime-local` value in the viewer's zone, such as 2026-11-02T15:00.
    pub run_at: String,
    /// The stored ISO run time, sent back unchanged when the field was not edited.
    pub saved_run_at: String,
    pub weekdays: BTreeSet<u8>,
    pub project_id: String,
    pub thread_id: String,
    pub saved_thread_id: String,
    pub thread_mode: ThreadMode,
    pub workspace_mode: WorkspaceMode,
    pub base_ref: String,
    pub start_from_origin: bool,
    pub existing_worktree_path: String,
    pub model_selection: Option<Value>,
    pub runtime_mode: String,
    pub interaction_mode: String,
    pub signature_enabled: bool,
    pub signature_header: String,
    pub signature_encoding: String,
    pub signature_prefix: String,
    /// Write-only: empty keeps the secret already stored on the server.
    pub signature_secret: String,
    pub max_delivery_age_minutes: String,
    pub replay_key: String,
    pub coalesce_key: String,
    pub coalesce_window_seconds: String,
    pub filters: Vec<FilterDraft>,
    pub saved_filters: Vec<FilterDraft>,
}

impl Default for Draft {
    /// `EMPTY_DRAFT`.
    fn default() -> Self {
        Self {
            editing_id: None,
            title: String::new(),
            prompt: String::new(),
            enabled: true,
            schedule_mode: ScheduleMode::Fixed,
            interval_minutes: "15".into(),
            time_of_day: "09:00".into(),
            run_at: String::new(),
            saved_run_at: String::new(),
            weekdays: [1, 2, 3, 4, 5].into(),
            project_id: String::new(),
            thread_id: String::new(),
            saved_thread_id: String::new(),
            thread_mode: ThreadMode::NewThread,
            workspace_mode: WorkspaceMode::Worktree,
            base_ref: String::new(),
            start_from_origin: true,
            existing_worktree_path: String::new(),
            model_selection: None,
            runtime_mode: "full-access".into(),
            interaction_mode: "default".into(),
            signature_enabled: false,
            signature_header: SIGNATURE_HEADER.into(),
            signature_encoding: "hex".into(),
            signature_prefix: SIGNATURE_PREFIX.into(),
            signature_secret: String::new(),
            max_delivery_age_minutes: String::new(),
            replay_key: String::new(),
            coalesce_key: String::new(),
            coalesce_window_seconds: String::new(),
            filters: Vec::new(),
            saved_filters: Vec::new(),
        }
    }
}

/// `toDateTimeLocalValue` in `tz`.
pub fn to_datetime_local(at: Timestamp, tz: &TimeZone) -> String {
    tz.to_datetime(at).strftime("%Y-%m-%dT%H:%M").to_string()
}

/// `new Date(value)` for a `datetime-local` value: a repeated hour takes its first instant,
/// a skipped one moves forward, as browsers do.
fn from_datetime_local(value: &str, tz: &TimeZone) -> Option<Timestamp> {
    let datetime: DateTime = value.parse().ok()?;
    tz.to_ambiguous_timestamp(datetime).compatible().ok()
}

/// `Date.toISOString`.
pub fn iso(at: Timestamp) -> String {
    format!(
        "{}.{:03}Z",
        at.strftime("%Y-%m-%dT%H:%M:%S"),
        at.subsec_millisecond()
    )
}

/// JS's `String(number)` for a whole or fractional minute count.
fn js_number_text(value: f64) -> String {
    if value.fract() == 0. && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// `taskToDraft`.
pub fn task_to_draft(task: &Value, tz: &TimeZone) -> Draft {
    let schedule = task.get("schedule").cloned().unwrap_or(Value::Null);
    let kind = str_field(&schedule, "type").unwrap_or_default();
    let webhook = kind == "webhook";
    let filters = filter_drafts(schedule.get("filters").filter(|_| webhook));
    let weekdays: BTreeSet<u8> = schedule
        .get("weekdays")
        .and_then(Value::as_array)
        .filter(|days| kind == "fixed_time" && !days.is_empty())
        .map(|days| {
            days.iter()
                .filter_map(Value::as_u64)
                .map(|d| d as u8)
                .collect()
        })
        .unwrap_or_else(|| (0..7).collect());
    let strategy = task.get("workspaceStrategy").cloned().unwrap_or(Value::Null);
    let workspace_mode = WorkspaceMode::parse(str_field(&strategy, "type").unwrap_or("worktree"));
    let run_at = str_field(&schedule, "runAt").filter(|_| kind == "once");
    let signature = schedule
        .get("signature")
        .filter(|s| webhook && s.is_object());
    let dedupe = |key: &str| {
        schedule
            .pointer(&format!("/dedupe/{key}"))
            .and_then(Value::as_str)
            .filter(|_| webhook)
            .unwrap_or_default()
            .to_owned()
    };
    let thread_id = str_field(task, "threadId").unwrap_or_default().to_owned();
    Draft {
        editing_id: str_field(task, "id").map(str::to_owned),
        title: str_field(task, "title").unwrap_or_default().to_owned(),
        prompt: str_field(task, "prompt").unwrap_or_default().to_owned(),
        enabled: task.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        schedule_mode: match kind {
            "once" => ScheduleMode::Once,
            "interval" => ScheduleMode::Interval,
            "webhook" => ScheduleMode::Webhook,
            _ => ScheduleMode::Fixed,
        },
        interval_minutes: match schedule.get("everyMs").and_then(Value::as_f64) {
            Some(ms) if kind == "interval" => js_number_text((ms / 60_000.).max(1.)),
            _ => "15".into(),
        },
        time_of_day: match str_field(&schedule, "timeOfDay") {
            Some(time) if kind == "fixed_time" => format!("{time:0>5}"),
            _ => "09:00".into(),
        },
        run_at: run_at
            .and_then(|at| at.parse::<Timestamp>().ok())
            .map(|at| to_datetime_local(at, tz))
            .unwrap_or_default(),
        saved_run_at: run_at.unwrap_or_default().to_owned(),
        weekdays,
        project_id: str_field(task, "projectId").unwrap_or_default().to_owned(),
        saved_thread_id: thread_id.clone(),
        thread_id,
        thread_mode: task_thread_mode(task),
        workspace_mode,
        base_ref: if workspace_mode == WorkspaceMode::Worktree {
            str_field(&strategy, "baseRef").unwrap_or_default().to_owned()
        } else {
            String::new()
        },
        start_from_origin: if workspace_mode == WorkspaceMode::Worktree {
            strategy.get("startFromOrigin").and_then(Value::as_bool) == Some(true)
        } else {
            true
        },
        existing_worktree_path: if workspace_mode == WorkspaceMode::ExistingWorktree {
            str_field(&strategy, "worktreePath").unwrap_or_default().to_owned()
        } else {
            String::new()
        },
        model_selection: task.get("modelSelection").filter(|v| v.is_object()).cloned(),
        runtime_mode: str_field(task, "runtimeMode").unwrap_or("full-access").to_owned(),
        interaction_mode: str_field(task, "interactionMode").unwrap_or("default").to_owned(),
        signature_enabled: signature.is_some(),
        signature_header: signature
            .and_then(|s| str_field(s, "header"))
            .unwrap_or(SIGNATURE_HEADER)
            .to_owned(),
        signature_encoding: signature
            .and_then(|s| str_field(s, "encoding"))
            .unwrap_or("hex")
            .to_owned(),
        signature_prefix: signature
            .map(|s| str_field(s, "prefix").unwrap_or_default())
            .unwrap_or(SIGNATURE_PREFIX)
            .to_owned(),
        signature_secret: String::new(),
        max_delivery_age_minutes: schedule
            .get("maxDeliveryAgeMinutes")
            .and_then(Value::as_i64)
            .filter(|_| webhook)
            .map(|m| m.to_string())
            .unwrap_or_default(),
        replay_key: dedupe("replayKey"),
        coalesce_key: dedupe("coalesceKey"),
        coalesce_window_seconds: schedule
            .pointer("/dedupe/coalesceWindowSeconds")
            .and_then(Value::as_i64)
            .filter(|_| webhook)
            .map(|s| s.to_string())
            .unwrap_or_default(),
        saved_filters: filters.clone(),
        filters,
    }
}

/// A toast's title and description.
pub type Problem = (String, String);

/// `scheduleDraftErrors`.
pub fn schedule_errors(draft: &Draft, tz: &TimeZone) -> Vec<Problem> {
    let invalid_run_time = |description: &str| vec![(t("Invalid run time"), t(description))];
    match draft.schedule_mode {
        ScheduleMode::Once => match from_datetime_local(&draft.run_at, tz) {
            None => invalid_run_time("Pick a date and time."),
            Some(at) if to_datetime_local(at, tz) != draft.run_at => {
                invalid_run_time("That time does not exist in your time zone.")
            }
            Some(_) => Vec::new(),
        },
        ScheduleMode::Fixed if draft.time_of_day.is_empty() => invalid_run_time("Pick a time."),
        ScheduleMode::Fixed | ScheduleMode::Interval => Vec::new(),
        ScheduleMode::Webhook => {
            if parse_max_delivery_age(&draft.max_delivery_age_minutes).is_err() {
                return vec![(
                    t("Invalid age limit"),
                    t_with(
                        "Enter whole minutes from 1 to {max}, or leave it blank.",
                        &[("max", &crate::i18n::number(MAX_DELIVERY_AGE_MINUTES))],
                    ),
                )];
            }
            let mut errors = Vec::new();
            for (description, value) in [
                (
                    "Duplicate request key must contain a valid request placeholder.",
                    &draft.replay_key,
                ),
                (
                    "Coalesce key must contain a valid request placeholder.",
                    &draft.coalesce_key,
                ),
            ] {
                let value = value.trim();
                if !value.is_empty() && !is_dedupe_template(value) {
                    errors.push((t("Invalid webhook settings"), t(description)));
                }
            }
            let window = draft.coalesce_window_seconds.trim();
            let seconds = js_number(window);
            if !window.is_empty() && (seconds.fract() != 0. || !(10. ..=3600.).contains(&seconds)) {
                errors.push((
                    t("Invalid webhook settings"),
                    t("Coalesce window must be whole seconds from 10 to 3600."),
                ));
            }
            errors
        }
    }
}

/// `scheduleFromDraft`: the schedule a save sends, or `None` while the draft has errors.
pub fn schedule_from_draft(draft: &Draft, tz: &TimeZone) -> Option<Value> {
    if !schedule_errors(draft, tz).is_empty() {
        return None;
    }
    match draft.schedule_mode {
        ScheduleMode::Once => {
            let saved = (!draft.saved_run_at.is_empty())
                .then(|| draft.saved_run_at.parse::<Timestamp>().ok())
                .flatten();
            if let Some(saved) = saved
                && to_datetime_local(saved, tz) == draft.run_at
            {
                return Some(json!({"type": "once", "runAt": draft.saved_run_at}));
            }
            // In an hour that repeats when clocks go back, keep the saved time's offset.
            let with_saved_offset = saved.and_then(|saved| {
                let civil: DateTime = draft.run_at.parse().ok()?;
                let offset = tz.to_offset(saved);
                offset.to_timestamp(civil).ok()
            });
            let at = with_saved_offset
                .filter(|at| to_datetime_local(*at, tz) == draft.run_at)
                .or_else(|| from_datetime_local(&draft.run_at, tz))?;
            Some(json!({"type": "once", "runAt": iso(at)}))
        }
        ScheduleMode::Webhook => {
            let max_age = parse_max_delivery_age(&draft.max_delivery_age_minutes).ok()?;
            let filters = parse_filters(&draft.filters).ok()?;
            let replay_key = draft.replay_key.trim();
            let coalesce_key = draft.coalesce_key.trim();
            let window = draft.coalesce_window_seconds.trim();
            let mut dedupe = Map::new();
            if !replay_key.is_empty() {
                dedupe.insert("replayKey".into(), json!(replay_key));
            }
            if !coalesce_key.is_empty() {
                dedupe.insert("coalesceKey".into(), json!(coalesce_key));
            }
            if !window.is_empty() {
                dedupe.insert(
                    "coalesceWindowSeconds".into(),
                    json!(js_number(window) as i64),
                );
            }
            let secret = draft.signature_secret.trim();
            let signature = if draft.signature_enabled {
                let mut signature = json!({
                    "header": draft.signature_header.trim(),
                    "encoding": draft.signature_encoding,
                    "prefix": draft.signature_prefix,
                });
                if !secret.is_empty() {
                    signature["secret"] = json!(secret);
                }
                signature
            } else {
                Value::Null
            };
            let mut schedule = json!({
                "type": "webhook",
                "signature": signature,
                "maxDeliveryAgeMinutes": max_age,
                "dedupe": dedupe,
            });
            // Only edited filters are sent; the server keeps the stored ones otherwise.
            if filters_changed(&draft.saved_filters, &draft.filters) {
                schedule["filters"] = json!(filters);
            }
            Some(schedule)
        }
        ScheduleMode::Interval => {
            let every = (js_number(&draft.interval_minutes) * 60_000.).round();
            Some(json!({"type": "interval", "everyMs": every}))
        }
        ScheduleMode::Fixed => {
            let mut schedule = json!({"type": "fixed_time", "timeOfDay": draft.time_of_day});
            if !(draft.weekdays.is_empty() || draft.weekdays.len() == 7) {
                schedule["weekdays"] = json!(draft.weekdays.iter().collect::<Vec<_>>());
            }
            Some(schedule)
        }
    }
}

/// `moveDraftToThread`.
pub fn move_draft_to_thread(draft: &Draft, thread_id: &str, project_id: &str) -> Draft {
    Draft {
        thread_id: thread_id.to_owned(),
        project_id: project_id.to_owned(),
        thread_mode: if draft.thread_mode == ThreadMode::NewThread {
            ThreadMode::Continue
        } else {
            draft.thread_mode
        },
        ..draft.clone()
    }
}

/// `unbindDraftFromThread`: leaves the thread but keeps the mode; new threads stay out of the
/// shared checkout.
pub fn unbind_draft_from_thread(draft: &Draft) -> Draft {
    if draft.thread_id.is_empty() {
        return draft.clone();
    }
    let root = draft.workspace_mode == WorkspaceMode::Root;
    Draft {
        thread_id: String::new(),
        workspace_mode: if root {
            WorkspaceMode::Worktree
        } else {
            draft.workspace_mode
        },
        start_from_origin: root || draft.start_from_origin,
        ..draft.clone()
    }
}

/// `changeDraftProject`.
pub fn change_draft_project(draft: &Draft, project_id: &str) -> Draft {
    if project_id == draft.project_id {
        return draft.clone();
    }
    Draft {
        project_id: project_id.to_owned(),
        base_ref: String::new(),
        existing_worktree_path: String::new(),
        ..unbind_draft_from_thread(draft)
    }
}

/// `scheduledTaskWorktreeBaseRef`: an empty base is the default branch, else `main` or `master`.
pub fn worktree_base_ref(base_ref: &str, refs: &[(String, bool)]) -> String {
    let picked = base_ref.trim();
    if !picked.is_empty() {
        return picked.to_owned();
    }
    if let Some((name, _)) = refs.iter().find(|(_, is_default)| *is_default) {
        return name.clone();
    }
    for name in ["main", "master"] {
        let remote = format!("origin/{name}");
        if let Some((found, _)) = refs.iter().find(|(r, _)| r == name || *r == remote) {
            return found.clone();
        }
    }
    "main".into()
}

/// What `scheduledTaskDefaultModel` needs from a provider instance.
pub struct Entry<'a> {
    pub instance_id: &'a str,
    pub ready: bool,
    /// (slug, isDefault, isLegacy).
    pub models: Vec<(&'a str, bool, bool)>,
}

/// `scheduledTaskDefaultModel`: the project's model, the environment's, then the advertised
/// default of the first ready instance.
pub fn default_model(
    project_selection: Option<&Value>,
    environment_selection: Option<&Value>,
    entries: &[Entry],
) -> Option<Value> {
    let available: Vec<&Entry> = entries.iter().filter(|e| e.ready).collect();
    let configured = project_selection
        .filter(|v| v.is_object())
        .or(environment_selection);
    for selection in [configured, environment_selection].into_iter().flatten() {
        let (Some(instance), Some(model)) =
            (str_field(selection, "instanceId"), str_field(selection, "model"))
        else {
            continue;
        };
        let usable = available.iter().any(|entry| {
            entry.instance_id == instance
                && entry
                    .models
                    .iter()
                    .find(|(slug, _, _)| *slug == model)
                    .is_none_or(|(_, _, legacy)| !legacy)
        });
        if usable {
            return Some(selection.clone());
        }
    }
    let models: Vec<(&str, &str, bool)> = available
        .iter()
        .flat_map(|entry| {
            entry
                .models
                .iter()
                .filter(|(_, _, legacy)| !legacy)
                .map(|(slug, is_default, _)| (entry.instance_id, *slug, *is_default))
        })
        .collect();
    let (instance, slug, _) = models
        .iter()
        .find(|(_, _, is_default)| *is_default)
        .or(models.first())?;
    Some(json!({"instanceId": instance, "model": slug}))
}

/// `defaultScheduledTaskProjectId`: a pinned open project, then any open one.
pub fn default_project_id<'a>(
    projects: impl IntoIterator<Item = (&'a str, bool, bool)>,
    scoped_to_project: bool,
) -> String {
    let all: Vec<(&str, bool, bool)> = projects.into_iter().collect();
    let open: Vec<&(&str, bool, bool)> = all.iter().filter(|(_, _, archived)| !archived).collect();
    open.iter()
        .find(|(_, pinned, _)| *pinned)
        .or(open.first())
        .map(|(id, _, _)| *id)
        .or(scoped_to_project.then(|| all.first().map(|(id, _, _)| *id)).flatten())
        .unwrap_or_default()
        .to_owned()
}

/// `formatDateTimeTimestamp` (medium date, short time) on `tz`'s wall clock.
pub fn format_date_time(iso: &str, format: TimestampFormat, tz: &TimeZone) -> String {
    let Ok(at) = iso.parse::<Timestamp>() else {
        return String::new();
    };
    let local = tz.to_datetime(at);
    let wall = chrono::NaiveDate::from_ymd_opt(local.year().into(), local.month() as u32, local.day() as u32)
        .and_then(|date| date.and_hms_opt(local.hour() as u32, local.minute() as u32, local.second() as u32));
    wall.map(|wall| intl::date_time_timestamp(wall, format)).unwrap_or_default()
}

/// US zones whose abbreviations en-US names (`timeZoneName: "short"`).
const US_ABBREVIATIONS: [(&str, &str); 12] = [
    ("EST", "ET"),
    ("EDT", "ET"),
    ("CST", "CT"),
    ("CDT", "CT"),
    ("MST", "MT"),
    ("MDT", "MT"),
    ("PST", "PT"),
    ("PDT", "PT"),
    ("AKST", "AKT"),
    ("AKDT", "AKT"),
    ("HST", "HST"),
    ("HDT", "HST"),
];

/// `scheduleTimeZoneLabel`: PST/PDT at a run time, PT without one. Zones en-US has no
/// abbreviation for read as their offset, `GMT+1`.
pub fn time_zone_label(time_zone: Option<&str>, run_at: Option<&str>) -> Option<String> {
    let name = time_zone?;
    if matches!(name, "Etc/UTC" | "UTC" | "GMT") {
        return Some("UTC".into());
    }
    let tz = TimeZone::get(name).ok()?;
    let at = run_at
        .and_then(|at| at.parse::<Timestamp>().ok())
        .unwrap_or_else(Timestamp::now);
    let info = tz.to_offset_info(at);
    let american = name.starts_with("America/") || name.starts_with("US/") || name == "Pacific/Honolulu";
    let abbreviation = info.abbreviation();
    if american && let Some((_, generic)) = US_ABBREVIATIONS.iter().find(|(a, _)| *a == abbreviation) {
        let phoenix = name == "America/Phoenix" || name == "US/Arizona";
        return Some(if run_at.is_some() || phoenix {
            abbreviation.to_owned()
        } else {
            (*generic).to_owned()
        });
    }
    let seconds = info.offset().seconds();
    if seconds == 0 {
        return Some("GMT".into());
    }
    let sign = if seconds < 0 { '-' } else { '+' };
    let (hours, minutes) = (seconds.abs() / 3600, seconds.abs() % 3600 / 60);
    Some(if minutes == 0 {
        format!("GMT{sign}{hours}")
    } else {
        format!("GMT{sign}{hours}:{minutes:02}")
    })
}

/// `scheduleLabel`.
pub fn schedule_label(
    schedule: &Value,
    format: TimestampFormat,
    time_zone: Option<&str>,
    run_at: Option<&str>,
    tz: &TimeZone,
) -> String {
    match str_field(schedule, "type") {
        Some("webhook") => t("On webhook"),
        Some("once") => t_with(
            "Once, {time}",
            &[("time", &format_date_time(str_field(schedule, "runAt").unwrap_or_default(), format, tz))],
        ),
        Some("interval") => {
            let ms = schedule.get("everyMs").and_then(Value::as_f64).unwrap_or(0.);
            let minutes = ms / 60_000.;
            if minutes.fract() == 0. {
                t_with("Every {minutes} min", &[("minutes", &crate::i18n::number(js_number_text(minutes)))])
            } else {
                t_with("Every {seconds} sec", &[("seconds", &crate::i18n::number((ms / 1000.).round()))])
            }
        }
        _ => {
            let days: BTreeSet<u64> = schedule
                .get("weekdays")
                .and_then(Value::as_array)
                .map(|d| d.iter().filter_map(Value::as_u64).filter(|d| *d <= 6).collect())
                .unwrap_or_default();
            let time = intl::time_of_day(str_field(schedule, "timeOfDay").unwrap_or_default(), format);
            let zone = time_zone_label(time_zone, run_at);
            let (source, args): (&str, Vec<(&str, String)>) = if days.is_empty() || days.len() == 7 {
                ("Daily at {time}", vec![])
            } else if days.len() == 5 && days.iter().all(|d| (1..=5).contains(d)) {
                ("Weekdays at {time}", vec![])
            } else {
                let ui = crate::i18n::locale();
                let names: Vec<&str> = days.iter().map(|d| intl::weekday(sunday_based(*d), false, ui)).collect();
                ("{days} at {time}", vec![("days", names.join(", "))])
            };
            let mut args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            args.push(("time", &time));
            match &zone {
                Some(zone) => {
                    args.push(("zone", zone));
                    t_with(&format!("{} {{zone}}", source), &args)
                }
                None => t_with(source, &args),
            }
        }
    }
}

/// `relativeLabel`: upcoming runs read "in 5m"; past ones as the timeline does.
pub fn relative_label(value: Option<&str>, now: Timestamp) -> String {
    let Some(at) = value.and_then(|v| v.parse::<Timestamp>().ok()) else {
        return t("Not scheduled");
    };
    let diff_ms = at.as_millisecond() - now.as_millisecond();
    if diff_ms <= 0 {
        let label = super::super::kit::ago(value.unwrap_or_default());
        return if label.is_empty() {
            t("Not scheduled")
        } else {
            label
        };
    }
    let minutes = (diff_ms + 59_999) / 60_000;
    if minutes < 2 {
        return t("in under a minute");
    }
    if minutes < 60 {
        return t_with("in {minutes}m", &[("minutes", &crate::i18n::number(minutes))]);
    }
    let hours = (minutes as f64 / 60.).round();
    if hours < 24. {
        return t_with("in {hours}h", &[("hours", &crate::i18n::number(hours))]);
    }
    t_with("in {days}d", &[("days", &crate::i18n::number((hours / 24.).round()))])
}

/// `webhookDeliveryLabel`.
pub fn delivery_label(outcome: &str, pending_window: bool) -> String {
    match outcome {
        "accepted" if pending_window => t("Opened window"),
        "accepted" => t_ctx("Ran", "webhook delivery outcome"),
        "dispatch_failed" => t("Run failed"),
        "duplicate" => t_ctx("Duplicate", "webhook delivery outcome"),
        "coalesced" => t("Coalesced"),
        "filtered" => t_ctx("Filtered", "webhook delivery outcome"),
        "rejected_signature" => t("Bad signature"),
        "disabled" => t("Task paused"),
        "rate_limited" => t("Rate limited"),
        "expired" => t("Too old"),
        other => other.replace('_', " "),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Error,
    Info,
    Outline,
}

/// `deliveryOutcomeVariant`.
pub fn delivery_tone(outcome: &str) -> Tone {
    match outcome {
        "accepted" => Tone::Success,
        "duplicate" | "coalesced" | "disabled" | "rate_limited" | "expired" => Tone::Warning,
        "dispatch_failed" | "rejected_signature" => Tone::Error,
        _ => Tone::Outline,
    }
}

/// `webhookAddress`: (address, copyable, note).
pub fn webhook_address(endpoint: &Value, http_base_url: Option<&str>) -> (String, bool, Option<&'static str>) {
    if let Some(url) = str_field(endpoint, "url") {
        return (url.to_owned(), true, None);
    }
    let path = str_field(endpoint, "path").unwrap_or_default();
    let joined = http_base_url
        .and_then(|base| url::Url::parse(base).ok())
        .and_then(|base| base.join(path).ok());
    let Some(url) = joined else {
        return (
            path.to_owned(),
            false,
            Some("Link this environment to T3 Connect for a public URL."),
        );
    };
    let note = if is_loopback(url.host_str().unwrap_or_default()) {
        "Only this computer can call this address. Link T3 Connect for a public URL."
    } else {
        "Works wherever this environment's address is reachable, for example over Tailscale or your own proxy. Link T3 Connect for a public URL."
    };
    (url.to_string(), true, Some(note))
}

fn is_loopback(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host == "::1"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `clampManagedRuntimeMode`: a mode above the administrator's ceiling falls to the ceiling.
pub fn clamp_runtime_mode(mode: &str, ceiling: Option<&str>) -> String {
    const RANKS: [&str; 4] = ["approval-required", "auto-accept-edits", "auto", "full-access"];
    let rank = |m: &str| RANKS.iter().position(|r| *r == m);
    match (rank(mode), ceiling.and_then(rank)) {
        (Some(mode_rank), Some(ceiling_rank)) if mode_rank > ceiling_rank => RANKS[ceiling_rank].into(),
        _ => mode.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const H12: TimestampFormat = TimestampFormat::Twelve;
    const H24: TimestampFormat = TimestampFormat::TwentyFour;

    fn la() -> TimeZone {
        TimeZone::get("America/Los_Angeles").unwrap()
    }

    fn legacy_task() -> Value {
        json!({
            "id": "legacy-task",
            "title": "Review issues",
            "prompt": "Review open issues",
            "enabled": true,
            "schedule": {"type": "interval", "everyMs": 60_000},
            "projectId": "project",
            "threadId": null,
            "workspaceStrategy": {"type": "worktree", "baseRef": "release"},
            "modelSelection": {"instanceId": "codex", "model": "gpt-5.4"},
            "runtimeMode": "full-access",
            "interactionMode": "default",
            "nextRunAt": null,
            "lastRunStatus": "never",
        })
    }

    fn with(task: Value, patch: Value) -> Value {
        let mut task = task;
        if let (Some(task), Some(patch)) = (task.as_object_mut(), patch.as_object()) {
            task.extend(patch.clone());
        }
        task
    }

    #[test]
    fn keeps_an_omitted_origin_flag_on_the_local_base_branch() {
        let draft = task_to_draft(&legacy_task(), &la());
        assert_eq!(draft.base_ref, "release");
        assert!(!draft.start_from_origin);
    }

    #[test]
    fn leaves_the_base_automatic_when_a_task_without_a_worktree_switches_to_one() {
        let task = with(legacy_task(), json!({"workspaceStrategy": {"type": "root"}}));
        assert_eq!(task_to_draft(&task, &la()).base_ref, "");
    }

    #[test]
    fn clears_the_old_projects_base_branch_and_checkout_when_the_project_changes() {
        let worktree = task_to_draft(&legacy_task(), &la());
        assert_eq!(change_draft_project(&worktree, "project"), worktree);
        let moved = change_draft_project(&worktree, "other");
        assert_eq!(moved.project_id, "other");
        assert_eq!(moved.workspace_mode, WorkspaceMode::Worktree);
        assert_eq!(moved.base_ref, "");
        let checkout = task_to_draft(
            &with(
                legacy_task(),
                json!({"workspaceStrategy": {"type": "existing_worktree", "worktreePath": "/work/project"}}),
            ),
            &la(),
        );
        assert_eq!(change_draft_project(&checkout, "other").existing_worktree_path, "");
    }

    #[test]
    fn pads_a_stored_single_digit_hour_so_the_time_input_shows_it() {
        let task = with(legacy_task(), json!({"schedule": {"type": "fixed_time", "timeOfDay": "9:05"}}));
        assert_eq!(task_to_draft(&task, &la()).time_of_day, "09:05");
    }

    #[test]
    fn keeps_a_fixed_run_time_and_rejects_a_cleared_one() {
        let task = with(legacy_task(), json!({"schedule": {"type": "fixed_time", "timeOfDay": "14:30"}}));
        let draft = task_to_draft(&task, &la());
        assert_eq!(
            schedule_from_draft(&draft, &la()),
            Some(json!({"type": "fixed_time", "timeOfDay": "14:30"}))
        );
        let cleared = Draft { time_of_day: String::new(), ..draft };
        assert_eq!(schedule_from_draft(&cleared, &la()), None);
    }

    #[test]
    fn unbinding_leaves_the_shared_checkout_for_a_new_worktree_from_the_remote() {
        let task = with(
            legacy_task(),
            json!({"threadId": "thread:bound", "workspaceStrategy": {"type": "root"}}),
        );
        let unbound = unbind_draft_from_thread(&task_to_draft(&task, &la()));
        assert_eq!(unbound.thread_id, "");
        assert_eq!(unbound.workspace_mode, WorkspaceMode::Worktree);
        assert!(unbound.start_from_origin);
    }

    #[test]
    fn round_trips_the_run_time_through_the_local_date_time_input() {
        let run_at = "2026-11-03T17:00:42.000Z";
        let task = with(legacy_task(), json!({"schedule": {"type": "once", "runAt": run_at}}));
        let draft = task_to_draft(&task, &la());
        assert_eq!(draft.schedule_mode, ScheduleMode::Once);
        assert_eq!(
            schedule_from_draft(&draft, &la()),
            Some(json!({"type": "once", "runAt": run_at}))
        );
        let moved = Draft { run_at: "2026-11-04T09:30".into(), ..draft.clone() };
        assert_eq!(
            schedule_from_draft(&moved, &la()),
            Some(json!({"type": "once", "runAt": "2026-11-04T17:30:00.000Z"}))
        );
        let cleared = Draft { run_at: String::new(), ..draft };
        assert_eq!(schedule_from_draft(&cleared, &la()), None);
    }

    #[test]
    fn rejects_a_time_skipped_by_daylight_saving() {
        let task = with(
            legacy_task(),
            json!({"schedule": {"type": "once", "runAt": "2027-03-14T18:00:00.000Z"}}),
        );
        let draft = Draft { run_at: "2027-03-14T02:30".into(), ..task_to_draft(&task, &la()) };
        assert_eq!(schedule_from_draft(&draft, &la()), None);
    }

    #[test]
    fn keeps_the_saved_offset_when_an_edit_stays_in_an_hour_that_repeats() {
        // 01:30 PST, the second 01:30 on 2026-11-01.
        let task = with(
            legacy_task(),
            json!({"schedule": {"type": "once", "runAt": "2026-11-01T09:30:00.000Z"}}),
        );
        let draft = Draft { run_at: "2026-11-01T01:35".into(), ..task_to_draft(&task, &la()) };
        assert_eq!(
            schedule_from_draft(&draft, &la()),
            Some(json!({"type": "once", "runAt": "2026-11-01T09:35:00.000Z"}))
        );
    }

    fn webhook_task(schedule: Value) -> Value {
        with(
            legacy_task(),
            json!({
                "schedule": schedule,
                "webhook": {"path": "/api/hooks/legacy-task/token", "url": null, "hasSecret": true},
            }),
        )
    }

    #[test]
    fn round_trips_dedupe_settings_clears_them_and_rejects_invalid_windows() {
        let dedupe = json!({
            "replayKey": "{{headers.delivery-id}}",
            "coalesceKey": "{{body.id}}",
            "coalesceWindowSeconds": 10,
        });
        let draft = task_to_draft(
            &webhook_task(json!({"type": "webhook", "signature": null, "dedupe": dedupe})),
            &la(),
        );
        let dedupe_of = |draft: &Draft| schedule_from_draft(draft, &la()).map(|s| s["dedupe"].clone());
        assert_eq!(dedupe_of(&draft), Some(dedupe.clone()));
        let blank = Draft {
            replay_key: " \n ".into(),
            coalesce_key: " \t ".into(),
            coalesce_window_seconds: String::new(),
            ..draft.clone()
        };
        assert_eq!(dedupe_of(&blank), Some(json!({})));
        let padded = Draft {
            replay_key: "  {{headers.delivery-id}}  ".into(),
            coalesce_key: "\t{{body.id}}\n".into(),
            ..draft.clone()
        };
        assert_eq!(dedupe_of(&padded), Some(dedupe.clone()));
        let no_window = Draft { coalesce_window_seconds: String::new(), ..draft.clone() };
        assert_eq!(
            dedupe_of(&no_window),
            Some(json!({"replayKey": "{{headers.delivery-id}}", "coalesceKey": "{{body.id}}"}))
        );
        for window in ["9", "3601", "1.5", "abc"] {
            let invalid = Draft { coalesce_window_seconds: window.into(), ..draft.clone() };
            assert_eq!(schedule_from_draft(&invalid, &la()), None, "{window}");
        }
    }

    #[test]
    fn keeps_a_stored_secret_when_the_secret_field_is_left_blank() {
        let signature = json!({"header": "x-signature", "encoding": "base64", "prefix": ""});
        let draft = task_to_draft(&webhook_task(json!({"type": "webhook", "signature": signature})), &la());
        assert_eq!(draft.schedule_mode, ScheduleMode::Webhook);
        assert_eq!(draft.signature_secret, "");
        assert_eq!(
            schedule_from_draft(&draft, &la()),
            Some(json!({"type": "webhook", "signature": signature, "maxDeliveryAgeMinutes": null, "dedupe": {}}))
        );
        let new_secret = Draft { signature_secret: " new ".into(), ..draft };
        assert_eq!(
            schedule_from_draft(&new_secret, &la()),
            Some(json!({
                "type": "webhook",
                "signature": {"header": "x-signature", "encoding": "base64", "prefix": "", "secret": "new"},
                "maxDeliveryAgeMinutes": null,
                "dedupe": {},
            }))
        );
    }

    #[test]
    fn round_trips_the_max_age_treats_blank_as_no_limit_and_rejects_an_invalid_limit() {
        let draft = task_to_draft(
            &webhook_task(json!({"type": "webhook", "signature": null, "maxDeliveryAgeMinutes": 90})),
            &la(),
        );
        assert_eq!(draft.max_delivery_age_minutes, "90");
        assert_eq!(schedule_from_draft(&draft, &la()).unwrap()["maxDeliveryAgeMinutes"], json!(90));
        for blank in ["", "  "] {
            let schedule = schedule_from_draft(
                &Draft { max_delivery_age_minutes: blank.into(), ..draft.clone() },
                &la(),
            )
            .unwrap();
            assert_eq!(schedule["maxDeliveryAgeMinutes"], Value::Null);
            assert_eq!(schedule["dedupe"], json!({}));
        }
        for invalid in ["0", "-5", "1.5", "abc", "1441"] {
            let draft = Draft { max_delivery_age_minutes: invalid.into(), ..draft.clone() };
            assert_eq!(schedule_from_draft(&draft, &la()), None, "{invalid}");
        }
    }

    #[test]
    fn sends_filters_only_when_the_form_changed_them() {
        let filters = json!([
            {"path": "headers.x-github-event", "op": "equals", "value": "pull_request"},
            {"path": "body.action", "op": "in", "value": ["opened", "reopened"]},
        ]);
        let signature = json!({"header": "x-signature", "encoding": "base64", "prefix": ""});
        let draft = task_to_draft(
            &webhook_task(json!({"type": "webhook", "signature": signature, "filters": filters})),
            &la(),
        );
        assert_eq!(
            draft.filters.iter().map(|f| f.op).collect::<Vec<_>>(),
            [FilterOp::Equals, FilterOp::In]
        );
        let renamed = Draft { title: "Renamed".into(), ..draft.clone() };
        assert!(schedule_from_draft(&renamed, &la()).unwrap().get("filters").is_none());
        let first = Draft { filters: draft.filters[..1].to_vec(), ..draft.clone() };
        assert_eq!(schedule_from_draft(&first, &la()).unwrap()["filters"], json!([filters[0]]));
        let cleared = Draft { filters: Vec::new(), ..draft.clone() };
        assert_eq!(schedule_from_draft(&cleared, &la()).unwrap()["filters"], json!([]));
        let blank_list = Draft {
            filters: vec![FilterDraft {
                path: "body.action".into(),
                op: FilterOp::In,
                value: " , ".into(),
                ..empty_filter()
            }],
            ..draft
        };
        assert_eq!(schedule_from_draft(&blank_list, &la()), None);
    }

    fn entries() -> Vec<Entry<'static>> {
        vec![Entry {
            instance_id: "codex",
            ready: true,
            models: vec![
                ("first-model", false, false),
                ("catalog-default", true, false),
                ("environment-model", false, false),
                ("project-model", false, false),
            ],
        }]
    }

    #[test]
    fn uses_the_advertised_default_instead_of_catalog_order_when_no_default_is_configured() {
        assert_eq!(
            default_model(None, None, &entries()),
            Some(json!({"instanceId": "codex", "model": "catalog-default"}))
        );
    }

    #[test]
    fn falls_back_to_the_environment_default_when_the_project_provider_is_unavailable() {
        let environment = json!({
            "instanceId": "codex",
            "model": "environment-model",
            "options": [{"id": "reasoning", "value": "high"}],
        });
        let project = json!({"instanceId": "unavailable", "model": "missing"});
        assert_eq!(
            default_model(Some(&project), Some(&environment), &entries()),
            Some(environment)
        );
    }

    #[test]
    fn defaults_a_new_task_to_a_pinned_open_project_and_to_an_archived_one_only_when_scoped() {
        assert_eq!(default_project_id([("a", false, false), ("b", true, false)], false), "b");
        assert_eq!(default_project_id([("x", false, true)], false), "");
        assert_eq!(default_project_id([("x", false, true)], true), "x");
    }

    #[test]
    fn rejects_dedupe_templates_without_a_request_placeholder() {
        let task = with(legacy_task(), json!({"schedule": {"type": "webhook", "signature": null}}));
        let draft = task_to_draft(&task, &la());
        let literal = Draft { replay_key: "literal".into(), ..draft.clone() };
        assert_eq!(schedule_from_draft(&literal, &la()), None);
        let broken = Draft { coalesce_key: "{{body.bad".into(), ..draft };
        assert_eq!(schedule_from_draft(&broken, &la()), None);
        assert!(is_dedupe_template("{{ body.pull_request.id }}-{{request}}"));
        assert!(!is_dedupe_template("{{bodyx}}"));
    }

    #[test]
    fn appends_the_server_zone_only_to_fixed_time_schedule_labels() {
        let utc = TimeZone::UTC;
        let label = |schedule: Value, zone: Option<&str>| schedule_label(&schedule, H24, zone, None, &utc);
        assert_eq!(
            label(json!({"type": "fixed_time", "timeOfDay": "16:31"}), Some("Etc/UTC")),
            "Daily at 16:31 UTC"
        );
        assert_eq!(label(json!({"type": "fixed_time", "timeOfDay": "09:00"}), None), "Daily at 09:00");
        assert_eq!(label(json!({"type": "interval", "everyMs": 60_000}), Some("Etc/UTC")), "Every 1 min");
        assert_eq!(label(json!({"type": "interval", "everyMs": 90_000}), None), "Every 90 sec");
        assert_eq!(label(json!({"type": "webhook", "signature": null}), Some("Etc/UTC")), "On webhook");
        assert_eq!(
            schedule_label(
                &json!({"type": "fixed_time", "timeOfDay": "09:00"}),
                H12,
                Some("America/Los_Angeles"),
                Some("2026-12-01T17:00:00Z"),
                &utc
            ),
            "Daily at 9:00 AM PST"
        );
        assert_eq!(time_zone_label(Some("America/New_York"), None).as_deref(), Some("ET"));
        assert_eq!(
            time_zone_label(Some("Asia/Kolkata"), Some("2026-12-01T17:00:00Z")).as_deref(),
            Some("GMT+5:30")
        );
    }

    #[test]
    fn labels_the_weekdays_a_schedule_runs_on_whatever_order_or_repeats_it_stores() {
        let label = |weekdays: Value| {
            schedule_label(
                &json!({"type": "fixed_time", "timeOfDay": "09:00", "weekdays": weekdays}),
                H24,
                None,
                None,
                &TimeZone::UTC,
            )
        };
        assert_eq!(label(json!([1, 1, 2, 3, 4])), "Mon, Tue, Wed, Thu at 09:00");
        assert_eq!(label(json!([0, 1, 2, 3, 4, 5, 6])), "Daily at 09:00");
        assert_eq!(label(json!([5, 1, 3])), "Mon, Wed, Fri at 09:00");
        assert_eq!(label(json!([5, 1, 2, 3, 4])), "Weekdays at 09:00");
    }

    #[test]
    fn shows_schedule_times_in_the_time_format_setting() {
        let daily = json!({"type": "fixed_time", "timeOfDay": "17:30"});
        let utc = TimeZone::UTC;
        assert_eq!(schedule_label(&daily, H24, None, None, &utc), "Daily at 17:30");
        assert_eq!(schedule_label(&daily, H12, None, None, &utc), "Daily at 5:30 PM");
        assert_eq!(schedule_label(&daily, TimestampFormat::Locale, None, None, &utc), "Daily at 5:30 PM");
        let midnight = schedule_label(&json!({"type": "fixed_time", "timeOfDay": "0:05"}), H24, None, None, &utc);
        assert_eq!(midnight, "Daily at 00:05");
        let once = json!({"type": "once", "runAt": "2026-11-21T01:30:00.000Z"});
        assert_eq!(schedule_label(&once, H24, None, None, &la()), "Once, Nov 20, 2026, 17:30");
        assert_eq!(schedule_label(&once, H12, None, None, &la()), "Once, Nov 20, 2026, 5:30 PM");
        // A German host writes its own clock and date; the UI language names the weekdays.
        intl::tests::host("de-DE");
        assert_eq!(schedule_label(&once, TimestampFormat::Locale, None, None, &la()), "Once, 20.11.2026, 17:30");
        crate::i18n::set_locale("de");
        let some = json!({"type": "fixed_time", "timeOfDay": "9:30", "weekdays": [0, 6]});
        assert!(schedule_label(&some, TimestampFormat::Locale, None, None, &utc).contains("So, Sa"));
        crate::i18n::set_locale("en");
    }

    #[test]
    fn upcoming_runs_read_as_relative_times() {
        let now: Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
        let at = |iso: &str| relative_label(Some(iso), now);
        assert_eq!(at("2026-12-01T10:00:30Z"), "in under a minute");
        assert_eq!(at("2026-12-01T10:05:00Z"), "in 5m");
        assert_eq!(at("2026-12-01T13:00:00Z"), "in 3h");
        assert_eq!(at("2026-12-04T10:00:00Z"), "in 3d");
        assert_eq!(relative_label(None, now), "Not scheduled");
    }

    #[test]
    fn filters_parse_as_the_server_schema_does() {
        let row = |path: &str, op: FilterOp, value: &str| FilterDraft {
            path: path.into(),
            op,
            value: value.into(),
            ..empty_filter()
        };
        assert_eq!(
            parse_filters(&[row(" body.action ", FilterOp::In, "opened, , reopened")]),
            Ok(vec![json!({"path": "body.action", "op": "in", "value": ["opened", "reopened"]})])
        );
        assert_eq!(
            parse_filters(&[row("headers", FilterOp::Exists, "ignored")]),
            Ok(vec![json!({"path": "headers", "op": "exists"})])
        );
        assert_eq!(
            parse_filters(&[row("bodyx", FilterOp::Equals, "a")]),
            Err("Filter 1 needs a path under body, headers or query, and a value.".into())
        );
        assert!(parse_filters(&vec![row("body", FilterOp::Exists, ""); 17]).is_err());
    }

    #[test]
    fn webhook_addresses_name_where_they_reach() {
        let endpoint = json!({"path": "/api/hooks/task/token", "url": null});
        assert_eq!(
            webhook_address(&endpoint, Some("http://127.0.0.1:3773")),
            (
                "http://127.0.0.1:3773/api/hooks/task/token".into(),
                true,
                Some("Only this computer can call this address. Link T3 Connect for a public URL.")
            )
        );
        assert!(!webhook_address(&endpoint, None).1);
        let public = json!({"path": "/x", "url": "https://hooks.example/x"});
        assert_eq!(webhook_address(&public, None), ("https://hooks.example/x".into(), true, None));
    }

    #[test]
    fn automatic_base_branches_prefer_the_default() {
        let refs = |list: &[(&str, bool)]| -> Vec<(String, bool)> {
            list.iter().map(|(n, d)| ((*n).to_owned(), *d)).collect()
        };
        assert_eq!(worktree_base_ref(" dev ", &[]), "dev");
        assert_eq!(worktree_base_ref("", &refs(&[("trunk", true), ("main", false)])), "trunk");
        assert_eq!(worktree_base_ref("", &refs(&[("origin/master", false)])), "origin/master");
        assert_eq!(worktree_base_ref("", &[]), "main");
    }

    #[test]
    fn runtime_modes_clamp_to_the_ceiling() {
        assert_eq!(clamp_runtime_mode("full-access", Some("auto")), "auto");
        assert_eq!(clamp_runtime_mode("approval-required", Some("auto")), "approval-required");
        assert_eq!(clamp_runtime_mode("full-access", None), "full-access");
    }
}
