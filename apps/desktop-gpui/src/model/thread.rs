//! One thread's projection from `orchestration.subscribeThread`, reduced like
//! `packages/client-runtime/src/state/orchestrationV2Projection.ts`, with visibility from
//! `packages/shared/src/orchestrationV2Timeline.ts`.

use super::{str_field, timestamp_ms, upsert};
use serde_json::Value;

/// A turn item with the fields the timeline reads parsed once; `raw` keeps the rest.
#[derive(Clone, Debug)]
pub struct TurnItem {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub run_id: Option<String>,
    pub ordinal: i64,
    pub local: bool,
    /// A fork's marker row (`visibility: "synthetic"`).
    pub synthetic: bool,
    /// The row's `sourceThreadId` when it is not the item's own `threadId`.
    pub source_thread: Option<String>,
    pub raw: Value,
}

impl TurnItem {
    pub fn parse(raw: Value, local: bool) -> Option<Self> {
        Some(Self {
            id: str_field(&raw, "id")?.to_owned(),
            kind: str_field(&raw, "type")?.to_owned(),
            status: str_field(&raw, "status").unwrap_or("completed").to_owned(),
            run_id: str_field(&raw, "runId").map(str::to_owned),
            ordinal: raw.get("ordinal").and_then(Value::as_i64).unwrap_or(0),
            local,
            synthetic: false,
            source_thread: None,
            raw,
        })
    }

    /// One `OrchestrationV2ProjectedTurnItem`.
    pub fn from_row(mut row: Value) -> Option<Self> {
        let visibility = str_field(&row, "visibility").unwrap_or("local");
        let local = visibility != "inherited" && visibility != "synthetic";
        let synthetic = visibility == "synthetic";
        let source = str_field(&row, "sourceThreadId").map(str::to_owned);
        let mut item = Self::parse(row.get_mut("item")?.take(), local)?;
        item.synthetic = synthetic;
        item.source_thread = source.filter(|s| Some(s.as_str()) != str_field(&item.raw, "threadId"));
        Some(item)
    }

    /// `sourceThreadId:sourceItemId`, which keys a timeline row.
    pub fn key(&self) -> (String, String) {
        let thread = self
            .source_thread
            .as_deref()
            .or_else(|| str_field(&self.raw, "threadId"))
            .unwrap_or("");
        (thread.to_owned(), self.id.clone())
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        str_field(&self.raw, key)
    }

    pub fn text(&self) -> &str {
        self.str("text").unwrap_or("")
    }

    pub fn streaming(&self) -> bool {
        self.raw.get("streaming").and_then(Value::as_bool) == Some(true)
    }

    pub fn in_progress(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "running" | "waiting")
    }

    pub fn started_ms(&self) -> Option<i64> {
        timestamp_ms(self.str("startedAt").or(self.str("updatedAt")))
    }

    pub fn updated_ms(&self) -> Option<i64> {
        timestamp_ms(self.str("completedAt").or(self.str("updatedAt")))
    }
}

#[derive(Clone, Debug)]
pub struct Run {
    pub id: String,
    pub status: String,
    pub ordinal: i64,
    pub user_message_id: Option<String>,
    pub queue_position: Option<i64>,
    pub raw: Value,
}

impl Run {
    fn parse(raw: Value) -> Option<Self> {
        Some(Self {
            id: str_field(&raw, "id")?.to_owned(),
            status: str_field(&raw, "status").unwrap_or("").to_owned(),
            ordinal: raw.get("ordinal").and_then(Value::as_i64).unwrap_or(0),
            user_message_id: str_field(&raw, "userMessageId").map(str::to_owned),
            queue_position: raw.get("queuePosition").and_then(Value::as_i64),
            raw,
        })
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.status.as_str(),
            "preparing" | "starting" | "running" | "waiting"
        )
    }

    /// `workStartedAt ?? startedAt ?? requestedAt`.
    pub fn work_started_ms(&self) -> Option<i64> {
        timestamp_ms(
            str_field(&self.raw, "workStartedAt")
                .or(str_field(&self.raw, "startedAt"))
                .or(str_field(&self.raw, "requestedAt")),
        )
    }

    pub fn completed_ms(&self) -> Option<i64> {
        timestamp_ms(str_field(&self.raw, "completedAt"))
    }

    pub fn started_ms(&self) -> Option<i64> {
        timestamp_ms(str_field(&self.raw, "startedAt").or(str_field(&self.raw, "requestedAt")))
    }
}

#[derive(Clone, Debug)]
pub struct RuntimeRequest {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub raw: Value,
}

impl RuntimeRequest {
    fn parse(raw: Value) -> Option<Self> {
        Some(Self {
            id: str_field(&raw, "id")?.to_owned(),
            kind: str_field(&raw, "kind").unwrap_or("").to_owned(),
            status: str_field(&raw, "status").unwrap_or("").to_owned(),
            raw,
        })
    }

    pub fn is_live(&self) -> bool {
        self.raw
            .pointer("/responseCapability/type")
            .and_then(Value::as_str)
            != Some("not_resumable")
    }

    pub fn supports_feedback(&self) -> bool {
        self.raw
            .pointer("/responseCapability/supportsFeedback")
            .and_then(Value::as_bool)
            == Some(true)
    }
}

/// A pending request paired with the turn item that carries its prompt, options or questions
/// (`packages/client-runtime/src/state/threadRequests.ts`).
pub struct PendingRequest<'a> {
    pub request: &'a RuntimeRequest,
    pub item: Option<&'a TurnItem>,
}

#[derive(Default, Clone)]
pub struct ThreadDetail {
    pub thread: Value,
    /// `visibleTurnItems` order, including rows hidden by `visible`.
    pub items: Vec<TurnItem>,
    /// Turn items a bounded window keeps outside its rows: interrupt requests and pending
    /// request cards, which a page or an update can bring into the timeline.
    pub retained: Vec<TurnItem>,
    /// Message text by id, which a deduped turn item copies back (`projection.messages`).
    messages: std::collections::HashMap<String, Value>,
    /// The first user message of `projection.messages` (its id, role, text and
    /// `workflowScript`), which opens a workflow coordinator's thread. A bounded window keeps
    /// the workflow script whatever else it leaves out.
    pub first_user_message: Option<Value>,
    /// The bounded window and its paging.
    pub history: super::history::History,
    pub runs: Vec<Run>,
    pub requests: Vec<RuntimeRequest>,
    pub plans: Vec<Value>,
    /// The projection's other entity lists, as the server sent them, for the lineage card's
    /// session menu and "Edit from here" (`providerSessions`, `checkpoints`, ...).
    pub entities: Entities,
    pub last_sequence: Option<u64>,
    pub loaded: bool,
    /// Bumped on every applied change so views can cache derived rows.
    pub revision: u64,
}

impl ThreadDetail {
    /// Applies one `OrchestrationV2ThreadStreamItem`.
    pub fn apply(&mut self, item: &Value) {
        self.apply_owned(item.clone());
    }

    /// [`apply`](Self::apply) on an item the caller gives up, which decodes in place.
    pub fn apply_owned(&mut self, mut item: Value) {
        match str_field(&item, "kind") {
            Some("snapshot") => {
                super::history::expand_id_table(&mut item, Some("projection"));
                self.history = super::history::History::from_snapshot(&item).unwrap_or_default();
                let mut projection = item.get_mut("projection").map(Value::take).unwrap_or(Value::Null);
                self.thread = projection.get("thread").cloned().unwrap_or(Value::Null);
                let thread_id = str_field(&self.thread, "id").unwrap_or("").to_owned();
                // `restoreSnapshotBodies`: only this thread's items carry blanked bodies.
                let take = |projection: &mut Value, key: &str| match projection.get_mut(key).map(Value::take) {
                    Some(Value::Array(list)) => list,
                    _ => Vec::new(),
                };
                let mut rows = take(&mut projection, "visibleTurnItems");
                let mut turn_items = take(&mut projection, "turnItems");
                {
                    let bodies = super::history::SnapshotBodies::new(&projection);
                    for row in &mut rows {
                        let local = str_field(row, "visibility") == Some("local")
                            || str_field(row, "sourceThreadId") == Some(thread_id.as_str());
                        if local && let Some(item) = row.get_mut("item") {
                            super::history::restore_item_bodies(item, &bodies);
                        }
                    }
                    for item in &mut turn_items {
                        super::history::restore_item_bodies(item, &bodies);
                    }
                }
                self.items = rows.into_iter().filter_map(TurnItem::from_row).collect();
                // `turnItems` repeats the local rows (or, `turnItemsOmitLocalVisible`, leaves them
                // out); what is left are the items kept outside the window.
                let shown: std::collections::HashSet<&str> =
                    self.items.iter().filter(|i| i.local).map(|i| i.id.as_str()).collect();
                self.retained = turn_items
                    .into_iter()
                    .filter(|item| str_field(item, "id").is_some_and(|id| !shown.contains(id)))
                    .filter_map(|item| TurnItem::parse(item, true))
                    .collect();
                let messages = take(&mut projection, "messages");
                self.first_user_message = messages
                    .iter()
                    .find(|m| str_field(m, "role") == Some("user"))
                    .map(opening_fields);
                self.messages = messages
                    .into_iter()
                    .filter_map(|mut m| {
                        let id = str_field(&m, "id")?.to_owned();
                        Some((id, m.get_mut("text")?.take()))
                    })
                    .collect();
                self.runs = list(&projection, "runs", Run::parse);
                self.requests = list(&projection, "runtimeRequests", RuntimeRequest::parse);
                self.plans = projection
                    .get("plans")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                self.entities = Entities::parse(&projection);
                self.last_sequence = item.get("snapshotSequence").and_then(Value::as_u64);
                self.loaded = true;
            }
            Some("event") => {
                let sequence = item.get("sequence").and_then(Value::as_u64);
                // A resumed stream can replay what this projection already holds.
                if let (Some(sequence), Some(last)) = (sequence, self.last_sequence)
                    && sequence <= last
                {
                    return;
                }
                if sequence.is_some() {
                    self.last_sequence = sequence;
                }
                if let Some(event) = item.get_mut("event").map(Value::take) {
                    self.apply_event(event);
                }
            }
            _ => return,
        }
        self.revision += 1;
    }

    fn apply_event(&mut self, mut event: Value) {
        let mut payload = event.get_mut("payload").map(Value::take).unwrap_or(Value::Null);
        match str_field(&event, "type") {
            Some("turn-item.updated") => {
                super::history::restore_item_bodies(&mut payload, &*self);
                if let Some(item) = TurnItem::parse(payload, true) {
                    self.upsert_item(item);
                }
            }
            Some("message.updated") => {
                // Message text also lands on its `*_message` turn item; keep them in step.
                let Some(message_id) = str_field(&payload, "id") else {
                    return;
                };
                let text = payload.get("text").cloned();
                if let Some(text) = &text {
                    self.messages.insert(message_id.to_owned(), text.clone());
                }
                let first = self.first_user_message.as_ref().and_then(|m| str_field(m, "id"));
                if str_field(&payload, "role") == Some("user")
                    && (first.is_none() || first == Some(message_id))
                {
                    self.first_user_message = Some(opening_fields(&payload));
                }
                let streaming = payload.get("streaming").cloned();
                for item in &mut self.items {
                    if item.str("messageId") == Some(message_id)
                        && let Some(object) = item.raw.as_object_mut()
                    {
                        if let Some(text) = &text {
                            object.insert("text".into(), text.clone());
                        }
                        if let Some(streaming) = &streaming {
                            object.insert("streaming".into(), streaming.clone());
                        }
                    }
                }
            }
            Some("run.created" | "run.updated") => {
                if let Some(mut run) = Run::parse(payload) {
                    // Keep a submitted output the payload leaves out.
                    if run.raw.get("output").is_none()
                        && let Some(existing) = self.runs.iter().find(|r| r.id == run.id)
                        && let (Some(output), Some(object)) =
                            (existing.raw.get("output").cloned(), run.raw.as_object_mut())
                    {
                        object.insert("output".into(), output);
                    }
                    upsert(&mut self.runs, run, |r| &r.id);
                }
            }
            Some("runtime-request.updated") => {
                if let Some(request) = RuntimeRequest::parse(payload) {
                    upsert(&mut self.requests, request, |r| &r.id);
                }
            }
            Some("plan.updated") => {
                if let Some(id) = str_field(&payload, "id").map(str::to_owned) {
                    match self
                        .plans
                        .iter()
                        .position(|p| str_field(p, "id") == Some(id.as_str()))
                    {
                        Some(index) => self.plans[index] = payload,
                        None => self.plans.push(payload),
                    }
                }
            }
            Some("provider-session.attached" | "provider-session.updated") => {
                upsert_value(&mut self.entities.provider_sessions, payload)
            }
            Some("provider-session.detached") => {
                let id = payload.get("providerSessionId").cloned();
                self.entities
                    .provider_sessions
                    .retain(|s| s.get("id").cloned() != id);
            }
            Some("provider-thread.updated") => {
                let placeholder = str_field(&payload, "status") == Some("not_loaded")
                    && ["firstRunOrdinal", "nativeThreadRef", "providerSessionId"]
                        .iter()
                        .all(|key| payload.get(*key).is_none_or(Value::is_null));
                if payload.get("appThreadId") == self.thread.get("id")
                    && !placeholder
                    && let (Some(id), Some(thread)) =
                        (payload.get("id").cloned(), self.thread.as_object_mut())
                {
                    thread.insert("activeProviderThreadId".into(), id);
                }
                upsert_value(&mut self.entities.provider_threads, payload)
            }
            Some("provider-turn.updated") => {
                upsert_value(&mut self.entities.provider_turns, payload)
            }
            Some("run-attempt.created" | "run-attempt.updated") => {
                upsert_value(&mut self.entities.attempts, payload)
            }
            Some("checkpoint-scope.created") => {
                upsert_value(&mut self.entities.checkpoint_scopes, payload)
            }
            Some("checkpoint.captured") => upsert_value(&mut self.entities.checkpoints, payload),
            Some("node.updated") => upsert_value(&mut self.entities.nodes, payload),
            Some("subagent.updated") => {
                let previous = str_field(&payload, "id").and_then(|id| {
                    self.entities.subagents.iter().rev().find(|s| str_field(s, "id") == Some(id)).cloned()
                });
                super::history::restore_subagent_bodies(&mut payload, previous.as_ref());
                upsert_value(&mut self.entities.subagents, payload)
            }
            Some("context-transfer.created" | "context-transfer.updated") => {
                upsert_value(&mut self.entities.context_transfers, payload)
            }
            Some(kind) if kind.starts_with("thread.") => {
                // Thread lifecycle events carry the whole app thread.
                if payload.get("id").is_some() && payload.get("runtimeMode").is_some() {
                    self.thread = payload;
                }
            }
            _ => {}
        }
    }

    /// New rows go before the first later local row by `(ordinal, id)`, as the client reducer does.
    /// On a bounded window, an item it never held that sits below the window is older history,
    /// which a page brings (`shouldDropMissingPartialTurnItem`).
    fn upsert_item(&mut self, mut item: TurnItem) {
        let partial = self.history.partial();
        let held = self.items.iter().position(|i| i.id == item.id);
        let retained = held
            .is_none()
            .then(|| self.retained.iter().position(|i| i.id == item.id))
            .flatten();
        if let Some(index) = retained {
            keep_deferred_work(&self.retained[index], &mut item);
        }
        if held.is_none() && partial && self.below_partial_window(&item) {
            if let Some(index) = retained {
                self.retained[index] = item;
            }
            return;
        }
        if partial && self.history.latest_local_turn_ordinal.is_none_or(|w| item.ordinal > w) {
            self.history.latest_local_turn_ordinal = Some(item.ordinal);
        }
        if let Some(index) = held {
            keep_deferred_work(&self.items[index], &mut item);
            self.items[index] = item;
            return;
        }
        if let Some(index) = retained {
            self.retained.remove(index);
        }
        let index = self
            .items
            .iter()
            .position(|other| {
                other.local && (other.ordinal, other.id.as_str()) > (item.ordinal, item.id.as_str())
            })
            .unwrap_or(self.items.len());
        self.items.insert(index, item);
    }

    /// `shouldDropMissingPartialTurnItem` for an item the rows do not hold.
    fn below_partial_window(&self, item: &TurnItem) -> bool {
        if let Some(run) = item.run_id.as_deref() {
            // A queued run keeps the ordinal it got when queued, so a later steer can raise
            // the watermark past it: items of an unfinished run are new, not unloaded history.
            if self.runs.iter().any(|r| {
                r.id == run
                    && matches!(
                        r.status.as_str(),
                        "preparing" | "queued" | "starting" | "running" | "waiting"
                    )
            }) {
                return false;
            }
            if self
                .items
                .iter()
                .any(|i| i.local && i.run_id.as_deref() == Some(run) && i.ordinal <= item.ordinal)
            {
                return false;
            }
        }
        if self.history.latest_local_turn_ordinal.is_some_and(|w| item.ordinal <= w) {
            return true;
        }
        self.items
            .iter()
            .filter(|i| i.local)
            .map(|i| i.ordinal)
            .min()
            .is_some_and(|oldest| item.ordinal < oldest)
    }

    /// The timeline's items and those the window keeps outside it, for lookups by id or run.
    pub fn all_items(&self) -> impl DoubleEndedIterator<Item = &TurnItem> {
        self.retained.iter().chain(&self.items)
    }

    pub fn run(&self, id: &str) -> Option<&Run> {
        self.runs.iter().find(|r| r.id == id)
    }

    /// The highest-ordinal live run (`threadExecution.ts`).
    pub fn active_run(&self) -> Option<&Run> {
        self.runs
            .iter()
            .filter(|r| r.is_active())
            .max_by_key(|r| r.ordinal)
    }

    /// `isTurnItemVisible`: rolled-back runs and still-queued turns stay out of the timeline.
    pub fn visible(&self, item: &TurnItem) -> bool {
        let run = item.run_id.as_deref().and_then(|id| self.run(id));
        if run.is_some_and(|r| r.status == "rolled_back") {
            return false;
        }
        if item.kind == "user_message"
            && item.str("inputIntent") == Some("queued_turn")
            && run.is_some_and(|r| {
                r.status == "queued" || (r.status == "cancelled" && r.started_ms().is_none())
            })
        {
            return false;
        }
        true
    }

    pub fn queued_runs(&self) -> Vec<&Run> {
        let mut runs: Vec<&Run> = self.runs.iter().filter(|r| r.status == "queued").collect();
        runs.sort_by_key(|r| r.queue_position.unwrap_or(r.ordinal));
        runs
    }

    pub fn queued_text(&self, run: &Run) -> String {
        let id = run.user_message_id.as_deref();
        self.items
            .iter()
            .find(|i| i.kind == "user_message" && i.str("messageId") == id)
            .map(|i| i.text().to_owned())
            .unwrap_or_default()
    }

    /// Pending requests the user can answer, paired with their turn items.
    pub fn pending_requests(&self) -> Vec<PendingRequest<'_>> {
        self.requests
            .iter()
            .filter(|r| {
                r.status == "pending"
                    && !matches!(r.kind.as_str(), "auth_refresh" | "dynamic_tool_call")
            })
            .map(|request| {
                let item_kind = if request.kind == "user_input" {
                    "user_input_request"
                } else {
                    "approval_request"
                };
                let item = self.all_items().rev().find(|i| {
                    i.kind == item_kind && i.str("requestId") == Some(request.id.as_str())
                });
                PendingRequest { request, item }
            })
            .collect()
    }

    pub fn runtime_mode(&self) -> &str {
        str_field(&self.thread, "runtimeMode").unwrap_or("full-access")
    }

    pub fn model_selection(&self) -> Option<&Value> {
        self.thread.get("modelSelection")
    }
}

/// What a message keeps as the thread's opening: enough for `resolveWorkflowOpening`.
fn opening_fields(message: &Value) -> Value {
    let mut fields = serde_json::Map::new();
    for key in ["id", "role", "text", "workflowScript"] {
        if let Some(value) = message.get(key) {
            fields.insert(key.into(), value.clone());
        }
    }
    Value::Object(fields)
}

/// An update to a collapsed work group's anchor keeps its wire-only cursor.
fn keep_deferred_work(existing: &TurnItem, item: &mut TurnItem) {
    if let (Some(deferred), Some(object)) = (existing.raw.get("deferredWork"), item.raw.as_object_mut())
        && !object.contains_key("deferredWork")
    {
        object.insert("deferredWork".into(), deferred.clone());
    }
}

impl super::history::Bodies for ThreadDetail {
    fn message_text(&self, id: &str) -> Option<&Value> {
        self.messages.get(id)
    }
    fn checkpoint_files(&self, id: &str) -> Option<&Value> {
        self.entities
            .checkpoints
            .iter()
            .rev()
            .find(|c| str_field(c, "id") == Some(id))
            .and_then(|c| c.get("files"))
    }
    fn subagent(&self, id: &str) -> Option<&Value> {
        self.entities.subagents.iter().rev().find(|s| str_field(s, "id") == Some(id))
    }
}

/// Projection entities kept as the server sends them.
#[derive(Default, Clone, Debug)]
pub struct Entities {
    pub provider_sessions: Vec<Value>,
    pub provider_threads: Vec<Value>,
    pub provider_turns: Vec<Value>,
    pub attempts: Vec<Value>,
    pub checkpoints: Vec<Value>,
    pub checkpoint_scopes: Vec<Value>,
    pub subagents: Vec<Value>,
    pub context_transfers: Vec<Value>,
    /// Execution nodes: a provider-native subagent thread's runless root turn is its status.
    pub nodes: Vec<Value>,
}

impl Entities {
    fn parse(projection: &Value) -> Self {
        let list = |key: &str| {
            projection
                .get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        Self {
            provider_sessions: list("providerSessions"),
            provider_threads: list("providerThreads"),
            provider_turns: list("providerTurns"),
            attempts: list("attempts"),
            checkpoints: list("checkpoints"),
            checkpoint_scopes: list("checkpointScopes"),
            subagents: list("subagents"),
            context_transfers: list("contextTransfers"),
            nodes: list("nodes"),
        }
    }
}

/// `upsertEntity` by `id`.
fn upsert_value(list: &mut Vec<Value>, payload: Value) {
    let id = payload.get("id").cloned();
    match list.iter().position(|e| id.is_some() && e.get("id") == id.as_ref()) {
        Some(index) => list[index] = payload,
        None => list.push(payload),
    }
}

impl ThreadDetail {
    /// `resolveThreadProviderSession`: the session the active run, else the thread, is on.
    pub fn provider_session(&self) -> Option<&Value> {
        let entities = &self.entities;
        let run_thread = self
            .runs
            .iter()
            .rev()
            .find(|r| r.is_active())
            .and_then(|r| r.raw.get("providerThreadId"))
            .filter(|v| !v.is_null());
        let provider_thread_id = run_thread.or_else(|| {
            self.thread
                .get("activeProviderThreadId")
                .filter(|v| !v.is_null())
        });
        let active = provider_thread_id.and_then(|id| {
            entities
                .provider_threads
                .iter()
                .find(|t| t.get("id") == Some(id))
        });
        let attached = active.or_else(|| {
            entities.provider_threads.iter().find(|t| {
                t.get("appThreadId") == self.thread.get("id")
                    && t.get("providerSessionId").is_some_and(|v| !v.is_null())
            })
        });
        match attached
            .and_then(|t| t.get("providerSessionId"))
            .filter(|v| !v.is_null())
        {
            Some(session) => entities
                .provider_sessions
                .iter()
                .find(|s| s.get("id") == Some(session)),
            None => entities.provider_sessions.iter().rev().find(|s| {
                !matches!(str_field(s, "status"), Some("stopped" | "error"))
            }),
        }
    }

    /// `canDetachThreadProviderSession`.
    pub fn can_detach(&self) -> bool {
        self.provider_session()
            .is_some_and(|s| !matches!(str_field(s, "status"), Some("stopped" | "error")))
    }

    /// `resolveLatestMergeBackRun`: the newest finished run, unless a newer one is under way.
    pub fn latest_merge_back_run(&self) -> Option<&Run> {
        let latest = self
            .runs
            .iter()
            .filter(|r| matches!(r.status.as_str(), "waiting" | "completed"))
            .max_by_key(|r| r.ordinal)?;
        let newer_active = self.runs.iter().any(|r| {
            r.ordinal > latest.ordinal
                && matches!(r.status.as_str(), "preparing" | "starting" | "running")
        });
        (!newer_active).then_some(latest)
    }
}

fn list<T>(projection: &Value, key: &str, parse: impl Fn(Value) -> Option<T>) -> Vec<T> {
    projection
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.iter().cloned().filter_map(&parse).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, kind: &str, ordinal: i64) -> Value {
        json!({"id": id, "type": kind, "ordinal": ordinal, "status": "completed", "runId": "r1", "updatedAt": "2026-01-01T00:00:00Z"})
    }

    fn snapshot(items: Vec<Value>) -> Value {
        json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
            "thread": {"id": "t", "runtimeMode": "full-access"},
            "visibleTurnItems": items.into_iter().enumerate().map(|(i, item)| json!({"position": i, "visibility": "local", "item": item})).collect::<Vec<_>>(),
            "runs": [{"id": "r1", "status": "running", "ordinal": 1, "startedAt": "2026-01-01T00:00:00Z"}],
            "runtimeRequests": [],
        }})
    }

    #[test]
    fn inserts_new_items_by_ordinal() {
        let mut detail = ThreadDetail::default();
        detail.apply(&snapshot(vec![
            item("a", "user_message", 1),
            item("c", "assistant_message", 3),
        ]));
        detail.apply(&json!({"kind": "event", "sequence": 2, "event": {"type": "turn-item.updated", "payload": item("b", "reasoning", 2)}}));
        let ids: Vec<&str> = detail.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        detail.apply(&json!({"kind": "event", "sequence": 3, "event": {"type": "turn-item.updated", "payload": item("d", "assistant_message", 9)}}));
        assert_eq!(detail.items.last().unwrap().id, "d");
        assert_eq!(detail.last_sequence, Some(3));
    }

    #[test]
    fn message_updates_reach_their_item() {
        let mut detail = ThreadDetail::default();
        let mut assistant = item("a", "assistant_message", 1);
        assistant["messageId"] = json!("m1");
        assistant["text"] = json!("he");
        detail.apply(&snapshot(vec![assistant]));
        detail.apply(&json!({"kind": "event", "event": {"type": "message.updated", "payload": {"id": "m1", "text": "hello", "streaming": false}}}));
        assert_eq!(detail.items[0].text(), "hello");
    }

    #[test]
    fn hides_queued_turns_and_rolled_back_runs() {
        let mut detail = ThreadDetail::default();
        let mut queued = item("q", "user_message", 2);
        queued["inputIntent"] = json!("queued_turn");
        queued["runId"] = json!("r2");
        detail.apply(&snapshot(vec![item("a", "user_message", 1), queued]));
        detail.apply(&json!({"kind": "event", "event": {"type": "run.created", "payload": {"id": "r2", "status": "queued", "ordinal": 2}}}));
        assert!(!detail.visible(&detail.items[1]));
        assert_eq!(detail.queued_runs().len(), 1);
        detail.apply(&json!({"kind": "event", "event": {"type": "run.updated", "payload": {"id": "r1", "status": "rolled_back", "ordinal": 1}}}));
        assert!(!detail.visible(&detail.items[0]));
    }

    #[test]
    fn pairs_pending_requests_with_items() {
        let mut detail = ThreadDetail::default();
        let mut approval = item("ap", "approval_request", 2);
        approval["requestId"] = json!("req");
        detail.apply(&snapshot(vec![approval]));
        detail.apply(&json!({"kind": "event", "event": {"type": "runtime-request.updated", "payload": {"id": "req", "kind": "command", "status": "pending", "responseCapability": {"type": "live"}}}}));
        let pending = detail.pending_requests();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].item.unwrap().id, "ap");
        assert!(pending[0].request.is_live());
    }
}
