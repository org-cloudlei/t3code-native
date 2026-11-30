//! A thread opened on a bounded window, as the web opens it: the wire forms the subscription
//! opts into (`orchestrationV2IdTable.ts`, `orchestrationV2DedupedBodies.ts`), the paging state
//! (`threadHistoryMerge.ts`'s `ThreadHistoryMeta`) and merging older pages into the projection
//! (`mergeOlderHistoryIntoProjection`).

use super::str_field;
use super::thread::{ThreadDetail, TurnItem};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// `ThreadHistoryMeta`: where the window starts and how loading older pages went.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// Opaque; the next older page starts here.
    pub cursor: Option<String>,
    pub has_more: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// An older page was merged in.
    pub expanded: bool,
    /// The newest local turn item ordinal the window held when it opened (or streamed since).
    pub latest_local_turn_ordinal: Option<i64>,
}

impl History {
    /// Read from a snapshot or a bounded snapshot; `None` when it says nothing about paging
    /// (a server that sends whole threads).
    pub fn from_snapshot(item: &Value) -> Option<Self> {
        let cursor = item.get("historyCursor");
        let has_more = item.get("hasMoreHistory");
        let latest = item.get("latestLocalTurnOrdinal");
        if cursor.is_none() && has_more.is_none() && latest.is_none() {
            return None;
        }
        Some(Self {
            cursor: cursor.and_then(Value::as_str).map(str::to_owned),
            has_more: has_more.and_then(Value::as_bool).unwrap_or(false),
            latest_local_turn_ordinal: latest.and_then(Value::as_i64),
            ..Default::default()
        })
    }

    /// The window is incomplete (`hasMoreHistory || historyCursor !== null`). `expanded` stays
    /// true after the last page, so it does not say this.
    pub fn partial(&self) -> bool {
        self.has_more || self.cursor.is_some()
    }

    /// `shouldShowLoadEarlierControl`.
    pub fn shows_control(&self) -> bool {
        self.has_more || self.error.is_some()
    }

    /// `applyHistoryPageMeta`.
    pub fn after_page(&self, next_cursor: Option<String>, has_more: bool) -> Self {
        Self {
            cursor: next_cursor,
            has_more,
            loading: false,
            error: None,
            expanded: true,
            latest_local_turn_ordinal: self.latest_local_turn_ordinal,
        }
    }
}

/// `HISTORY_LOAD_ERROR` and the other errors `loadEarlier` reports.
pub const HISTORY_LOAD_ERROR: &str = "Could not load earlier activity.";
pub const WORK_HISTORY_CHANGED_ERROR: &str = "Work history changed. Retry loading it.";

fn is_id_key(key: &str) -> bool {
    key == "id" || key.ends_with("Id")
}

fn is_id_list_key(key: &str) -> bool {
    key.ends_with("Ids")
}

fn expand_record(record: &mut Map<String, Value>, ids: &[Value]) {
    for (key, value) in record.iter_mut() {
        match value {
            Value::Number(index) if is_id_key(key) => {
                *value = index
                    .as_u64()
                    .and_then(|index| ids.get(index as usize))
                    .cloned()
                    .unwrap_or(Value::Null);
            }
            Value::Array(list) if is_id_list_key(key) => {
                for entry in list {
                    if let Some(index) = entry.as_u64() {
                        *entry = ids.get(index as usize).cloned().unwrap_or(Value::Null);
                    }
                }
            }
            Value::Object(item) if key == "item" => expand_record(item, ids),
            _ => {}
        }
    }
}

/// `expandRecordIds`: on each record of `container` (its array elements and object values) and
/// each record's `item`, values under `id`, `*Id` and `*Ids` index `ids`. Takes the table off
/// `holder` (`ids`) and expands `holder[key]`, or `holder` itself for `None`.
pub fn expand_id_table(holder: &mut Value, key: Option<&str>) {
    let Some(Value::Array(ids)) = holder.as_object_mut().and_then(|o| o.remove("ids")) else {
        return;
    };
    let container = match key {
        Some(key) => holder.get_mut(key),
        None => Some(holder),
    };
    let Some(Value::Object(container)) = container else {
        return;
    };
    for value in container.values_mut() {
        match value {
            Value::Array(records) => {
                for record in records {
                    if let Value::Object(record) = record {
                        expand_record(record, &ids);
                    }
                }
            }
            Value::Object(record) => expand_record(record, &ids),
            _ => {}
        }
    }
}

/// `DedupedBodySource`: the records a blanked body is copied back from.
pub trait Bodies {
    fn message_text(&self, id: &str) -> Option<&Value>;
    fn checkpoint_files(&self, id: &str) -> Option<&Value>;
    fn subagent(&self, id: &str) -> Option<&Value>;
}

/// A snapshot's own records.
pub struct SnapshotBodies<'a> {
    messages: HashMap<&'a str, &'a Value>,
    checkpoints: HashMap<&'a str, &'a Value>,
    subagents: HashMap<&'a str, &'a Value>,
}

impl<'a> SnapshotBodies<'a> {
    pub fn new(projection: &'a Value) -> Self {
        let records = |list: &str| {
            projection
                .get(list)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        };
        let field = |records: &'a Value, field: &'a str| {
            records
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |r| Some((str_field(r, "id")?, r.get(field)?)))
        };
        // A later record with the same id wins, as `findLast` reads them.
        Self {
            messages: projection.get("messages").map(|m| field(m, "text").collect()).unwrap_or_default(),
            checkpoints: projection
                .get("checkpoints")
                .map(|c| field(c, "files").collect())
                .unwrap_or_default(),
            subagents: records("subagents")
                .filter_map(|r| Some((str_field(r, "id")?, r)))
                .collect(),
        }
    }
}

impl Bodies for SnapshotBodies<'_> {
    fn message_text(&self, id: &str) -> Option<&Value> {
        self.messages.get(id).copied()
    }
    fn checkpoint_files(&self, id: &str) -> Option<&Value> {
        self.checkpoints.get(id).copied()
    }
    fn subagent(&self, id: &str) -> Option<&Value> {
        self.subagents.get(id).copied()
    }
}

fn marked(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

/// `restoreSubagentBodies`: a marked prompt or result comes back from the record held before.
pub fn restore_subagent_bodies(value: &mut Value, previous: Option<&Value>) {
    let Some(previous) = previous else { return };
    let prompt = marked(value, "promptOmitted") && !marked(previous, "promptOmitted");
    let result = marked(value, "resultOmitted") && !marked(previous, "resultOmitted");
    let Some(object) = value.as_object_mut() else { return };
    if prompt {
        object.remove("promptOmitted");
        object.insert("prompt".into(), previous.get("prompt").cloned().unwrap_or(Value::Null));
    }
    if result {
        object.remove("resultOmitted");
        object.insert("result".into(), previous.get("result").cloned().unwrap_or(Value::Null));
    }
}

/// `restoreTurnItemBodies`.
pub fn restore_item_bodies(item: &mut Value, bodies: &dyn Bodies) {
    match str_field(item, "type") {
        Some("user_message" | "assistant_message") if marked(item, "textOmitted") => {
            let text = str_field(item, "messageId").and_then(|id| bodies.message_text(id)).cloned();
            if let (Some(text), Some(object)) = (text, item.as_object_mut()) {
                object.remove("textOmitted");
                object.insert("text".into(), text);
            }
        }
        Some("checkpoint") if marked(item, "filesOmitted") => {
            let files = str_field(item, "checkpointId")
                .and_then(|id| bodies.checkpoint_files(id))
                .cloned();
            if let (Some(files), Some(object)) = (files, item.as_object_mut()) {
                object.remove("filesOmitted");
                object.insert("files".into(), files);
            }
        }
        Some("subagent") if marked(item, "promptOmitted") || marked(item, "resultOmitted") => {
            let previous = str_field(item, "subagentId").and_then(|id| bodies.subagent(id)).cloned();
            restore_subagent_bodies(item, previous.as_ref());
        }
        _ => {}
    }
}

/// What a history page request asks for (`fetchEnvironmentThreadHistoryPage`).
#[derive(Clone, Debug, PartialEq)]
pub struct PageQuery {
    pub cursor: String,
    pub through_entry_id: Option<String>,
    /// `conversation`, `work`, or the whole timeline.
    pub view: Option<&'static str>,
}

impl PageQuery {
    /// `/api/orchestration/threads/:threadId/history` with the web's query.
    pub fn path(&self, thread_id: &str) -> String {
        let mut url = url::Url::parse("http://x/").expect("static url");
        url.path_segments_mut()
            .expect("static url")
            .extend(["api", "orchestration", "threads", thread_id, "history"]);
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("cursor", &self.cursor);
            query.append_pair("compactIds", "1");
            if self.through_entry_id.is_none() {
                query.append_pair("deferWork", "1");
            }
            if let Some(view) = self.view {
                query.append_pair("view", view);
            }
            if let Some(through) = &self.through_entry_id {
                query.append_pair("throughEntryId", through);
            }
        }
        format!("{}?{}", url.path(), url.query().unwrap_or(""))
    }
}

/// An `OrchestrationV2ThreadHistoryPage`, its ID table expanded.
pub struct Page {
    pub items: Vec<Value>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub subagents: Vec<Value>,
}

impl Page {
    pub fn decode(mut body: Value) -> Self {
        expand_id_table(&mut body, None);
        let take = |body: &mut Value, key: &str| match body.get_mut(key).map(Value::take) {
            Some(Value::Array(list)) => list,
            _ => Vec::new(),
        };
        Self {
            items: take(&mut body, "items"),
            subagents: take(&mut body, "subagents"),
            next_cursor: str_field(&body, "nextCursor").map(str::to_owned),
            has_more: body.get("hasMoreHistory").and_then(Value::as_bool).unwrap_or(false),
        }
    }

    /// `startsTurn`: steers join a running turn; every other user message opens one, and every
    /// notification is a response boundary.
    pub fn starts_turn(&self) -> bool {
        self.items.iter().filter_map(|row| row.get("item")).any(|item| {
            match str_field(item, "type") {
                Some("notification") => true,
                Some("user_message") => !matches!(
                    str_field(item, "inputIntent"),
                    Some("steer" | "promoted_queued_to_steer")
                ),
                _ => false,
            }
        })
    }
}

impl ThreadDetail {
    /// `mergeOlderHistoryIntoProjection`, then `mergeOlderSubagentsIntoProjection`. `work` is a
    /// collapsed work group's anchor and the cursor of its next page; without it the page is
    /// older history. Returns whether the timeline changed.
    pub fn merge_page(&mut self, page: Page, work: Option<(&str, Option<String>)>) -> bool {
        let added = self.merge_subagents(page.subagents);
        let changed = self.merge_rows(page.items, work);
        if added || changed {
            self.revision += 1;
        }
        changed
    }

    fn merge_subagents(&mut self, older: Vec<Value>) -> bool {
        let held: HashSet<String> = self
            .entities
            .subagents
            .iter()
            .filter_map(|s| str_field(s, "id").map(str::to_owned))
            .collect();
        let added: Vec<Value> = older
            .into_iter()
            .filter(|s| str_field(s, "id").is_some_and(|id| !held.contains(id)))
            .collect();
        if added.is_empty() {
            return false;
        }
        let mut subagents = added;
        subagents.append(&mut self.entities.subagents);
        self.entities.subagents = subagents;
        true
    }

    fn merge_rows(&mut self, rows: Vec<Value>, work: Option<(&str, Option<String>)>) -> bool {
        if rows.is_empty() && work.is_none() {
            return false;
        }
        let thread_id = str_field(&self.thread, "id").unwrap_or("").to_owned();
        let anchor = match work {
            Some((anchor_id, _)) => {
                let Some(start) = self.items.iter().position(|i| i.id == anchor_id) else {
                    return false;
                };
                let Some(deferred) = self.items[start].raw.get("deferredWork").cloned() else {
                    return false;
                };
                let last = deferred.get("lastOrdinal").and_then(Value::as_i64).unwrap_or(i64::MAX);
                Some((start, deferred, last))
            }
            None => None,
        };
        let current: HashMap<(String, String), usize> = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.key(), index))
            .collect();
        let rolled_back: HashSet<&str> = self
            .runs
            .iter()
            .filter(|r| r.status == "rolled_back")
            .map(|r| r.id.as_str())
            .collect();
        let mut page_keys: HashSet<(String, String)> = HashSet::new();
        let mut page: Vec<TurnItem> = Vec::new();
        let mut unhidden: HashSet<String> = HashSet::new();
        for row in rows {
            let Some(mut item) = TurnItem::from_row(row) else { continue };
            if let Some((start, _, last)) = &anchor {
                let anchor = &self.items[*start];
                if item.key().0 != anchor.key().0 || item.ordinal < anchor.ordinal || item.ordinal > *last {
                    continue;
                }
            }
            let key = item.key();
            if page_keys.contains(&key) {
                continue;
            }
            if let Some(&index) = current.get(&key) {
                item = self.items[index].clone();
            } else if item.local || key.0 == thread_id {
                // Live items the window hides stay hidden. The snapshot also keeps interrupt
                // requests and pending request cards outside the window; their page shows them.
                if let Some(held) = self.retained.iter().find(|r| r.id == item.id) {
                    if !matches!(
                        held.kind.as_str(),
                        "run_interrupt_request" | "approval_request" | "user_input_request"
                    ) || !self.visible(held)
                    {
                        continue;
                    }
                    item = TurnItem { local: true, ..held.clone() };
                    unhidden.insert(item.id.clone());
                }
                // A rollback can land before a page for rows outside the loaded window.
                if item.run_id.as_deref().is_some_and(|run| rolled_back.contains(run)) {
                    continue;
                }
            }
            page_keys.insert(key);
            page.push(item);
        }
        if page.is_empty() && work.is_none() {
            return false;
        }
        self.retained.retain(|r| !unhidden.contains(&r.id));
        let merged = match (anchor, work) {
            (Some((start, deferred, last)), Some((_, next_cursor))) => {
                let source = self.items[start].key().0;
                let mut end = start + 1;
                while end < self.items.len() {
                    let row = &self.items[end];
                    if row.key().0 != source || row.synthetic || row.ordinal > last {
                        break;
                    }
                    end += 1;
                }
                let mut updated = self.items[start].clone();
                if let Some(object) = updated.raw.as_object_mut() {
                    match next_cursor {
                        None => {
                            object.remove("deferredWork");
                        }
                        Some(cursor) => {
                            let mut deferred = deferred;
                            deferred["cursor"] = Value::String(cursor);
                            object.insert("deferredWork".into(), deferred);
                        }
                    }
                }
                let anchor_key = updated.key();
                let mut section: Vec<TurnItem> = page
                    .into_iter()
                    .chain(
                        self.items[start..end]
                            .iter()
                            .filter(|i| !page_keys.contains(&i.key()))
                            .cloned(),
                    )
                    .map(|i| if i.key() == anchor_key { updated.clone() } else { i })
                    .collect();
                section.sort_by_key(|i| i.ordinal);
                let mut items: Vec<TurnItem> = self.items.drain(..start).collect();
                items.extend(section);
                items.extend(self.items.drain(end - start..));
                items
            }
            _ => interleave(std::mem::take(&mut self.items), page, &page_keys),
        };
        let changed = merged.len() != self.items.len()
            || merged.iter().zip(&self.items).any(|(a, b)| a.key() != b.key() || a.raw != b.raw);
        self.items = merged;
        changed
    }
}

/// `interleavePage`: a page is a contiguous range, so current rows before its first shared row
/// are older than it, and its new rows sit just before the next row both lists hold.
fn interleave(
    current: Vec<TurnItem>,
    page: Vec<TurnItem>,
    page_keys: &HashSet<(String, String)>,
) -> Vec<TurnItem> {
    let index: HashMap<(String, String), usize> = current
        .iter()
        .enumerate()
        .map(|(i, item)| (item.key(), i))
        .collect();
    let len = current.len();
    let mut current: Vec<Option<TurnItem>> = current.into_iter().map(Some).collect();
    let mut merged = Vec::with_capacity(current.len() + page.len());
    let mut pending: Vec<TurnItem> = Vec::new();
    let mut next = 0;
    let mut emit_through = |end: usize, merged: &mut Vec<TurnItem>, next: &mut usize| {
        while *next < end {
            if let Some(row) = current[*next].take()
                && !page_keys.contains(&row.key())
            {
                merged.push(row);
            }
            *next += 1;
        }
    };
    for row in page {
        match index.get(&row.key()) {
            None => pending.push(row),
            Some(&at) => {
                emit_through(at + 1, &mut merged, &mut next);
                merged.append(&mut pending);
                merged.push(row);
            }
        }
    }
    merged.append(&mut pending);
    emit_through(len, &mut merged, &mut next);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn expands_the_id_table_on_records_and_their_items() {
        let mut item = json!({
            "kind": "snapshot",
            "ids": ["thread-1", "item-1", "run-1", "msg-1"],
            "projection": {
                "thread": {"id": 0, "title": "T", "lineage": {"parentThreadId": 5}},
                "visibleTurnItems": [{"position": 0, "sourceThreadId": 0, "sourceItemId": 1,
                    "item": {"id": 1, "threadId": 0, "runId": 2, "messageId": 3, "ordinal": 4}}],
                "runs": [{"id": 2, "attemptIds": [2, 0], "ordinal": 1}],
            }
        });
        expand_id_table(&mut item, Some("projection"));
        assert!(item.get("ids").is_none());
        let projection = &item["projection"];
        assert_eq!(projection["thread"]["id"], "thread-1");
        // Only records and their `item` are interned; nested objects stay as sent.
        assert_eq!(projection["thread"]["lineage"]["parentThreadId"], 5);
        let row = &projection["visibleTurnItems"][0];
        assert_eq!(row["sourceItemId"], "item-1");
        assert_eq!(row["item"]["messageId"], "msg-1");
        assert_eq!(row["item"]["ordinal"], 4);
        assert_eq!(projection["runs"][0]["attemptIds"], json!(["run-1", "thread-1"]));
    }

    #[test]
    fn restores_deduped_bodies_from_their_records() {
        let projection = json!({
            "messages": [{"id": "m1", "text": "hello"}],
            "checkpoints": [{"id": "c1", "files": [{"path": "a.ts"}]}],
            "subagents": [{"id": "s1", "prompt": "do it", "result": "done"}],
        });
        let bodies = SnapshotBodies::new(&projection);
        let mut message = json!({"type": "assistant_message", "messageId": "m1", "text": "", "textOmitted": true});
        restore_item_bodies(&mut message, &bodies);
        assert_eq!(message, json!({"type": "assistant_message", "messageId": "m1", "text": "hello"}));
        let mut checkpoint = json!({"type": "checkpoint", "checkpointId": "c1", "files": [], "filesOmitted": true});
        restore_item_bodies(&mut checkpoint, &bodies);
        assert_eq!(checkpoint["files"][0]["path"], "a.ts");
        let mut subagent = json!({"type": "subagent", "subagentId": "s1", "prompt": "", "promptOmitted": true, "result": "fresh"});
        restore_item_bodies(&mut subagent, &bodies);
        assert_eq!(subagent["prompt"], "do it");
        assert_eq!(subagent["result"], "fresh");
        assert!(subagent.get("promptOmitted").is_none());
        // A record that is itself still marked restores nothing.
        let mut marked = json!({"id": "s1", "result": null, "resultOmitted": true});
        restore_subagent_bodies(&mut marked, Some(&json!({"result": null, "resultOmitted": true})));
        assert_eq!(marked["resultOmitted"], true);
    }

    #[test]
    fn page_query_matches_the_web() {
        let older = PageQuery { cursor: "abc=".into(), through_entry_id: None, view: None };
        assert_eq!(
            older.path("thread 1"),
            "/api/orchestration/threads/thread%201/history?cursor=abc%3D&compactIds=1&deferWork=1"
        );
        let find = PageQuery { cursor: "c".into(), through_entry_id: Some("m1".into()), view: Some("conversation") };
        assert_eq!(
            find.path("t"),
            "/api/orchestration/threads/t/history?cursor=c&compactIds=1&view=conversation&throughEntryId=m1"
        );
    }

    fn row(id: &str, kind: &str, ordinal: i64, run: &str, extra: Value) -> Value {
        let mut item = json!({"id": id, "threadId": "t", "type": kind, "ordinal": ordinal, "runId": run,
            "status": "completed", "updatedAt": "2026-01-01T00:00:00Z"});
        item.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        json!({"position": 0, "visibility": "local", "sourceThreadId": "t", "sourceItemId": id, "item": item})
    }

    fn window(rows: Vec<Value>, runs: Value) -> ThreadDetail {
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "snapshotSequence": 10,
            "historyCursor": "c1", "hasMoreHistory": true, "latestLocalTurnOrdinal": 12,
            "projection": {"thread": {"id": "t"}, "visibleTurnItems": rows, "runs": runs, "runtimeRequests": []}}));
        detail
    }

    fn ids(detail: &ThreadDetail) -> Vec<&str> {
        detail.items.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn a_bounded_snapshot_restores_its_compact_forms() {
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({
            "kind": "snapshot", "snapshotSequence": 4,
            "historyCursor": "c1", "hasMoreHistory": true, "latestLocalTurnOrdinal": 6,
            "turnItemsOmitLocalVisible": true,
            "ids": ["t", "u5", "a6", "m5", "m6", "req", "card", "r1"],
            "projection": {
                "thread": {"id": 0},
                "visibleTurnItems": [
                    {"position": 0, "visibility": "local", "sourceThreadId": 0, "sourceItemId": 1,
                     "item": {"id": 1, "threadId": 0, "type": "user_message", "ordinal": 5, "runId": 7,
                              "messageId": 3, "text": "", "textOmitted": true}},
                    {"position": 1, "visibility": "local", "sourceThreadId": 0, "sourceItemId": 2,
                     "item": {"id": 2, "threadId": 0, "type": "assistant_message", "ordinal": 6, "runId": 7,
                              "messageId": 4, "text": "", "textOmitted": true}},
                ],
                // Only the card the window keeps outside its rows; the rows' items are left out.
                "turnItems": [{"id": 6, "threadId": 0, "type": "approval_request", "ordinal": 1,
                               "runId": 7, "requestId": 5, "status": "pending"}],
                "messages": [{"id": 3, "text": "go"}, {"id": 4, "text": "done"}],
                "runs": [{"id": 7, "status": "waiting", "ordinal": 1}],
                "runtimeRequests": [{"id": 5, "kind": "command", "status": "pending"}],
            }
        }));
        assert_eq!(ids(&detail), ["u5", "a6"]);
        assert_eq!(detail.items[0].text(), "go");
        assert_eq!(detail.items[1].text(), "done");
        assert!(detail.items[1].raw.get("textOmitted").is_none());
        assert_eq!(detail.retained.len(), 1);
        let pending = detail.pending_requests();
        assert_eq!(pending[0].item.map(|i| i.id.as_str()), Some("card"));
        assert_eq!(detail.history.cursor.as_deref(), Some("c1"));
        assert!(detail.history.has_more && detail.history.shows_control());
        assert_eq!(detail.history.latest_local_turn_ordinal, Some(6));
        // A live update repeats a message body the stream just sent.
        detail.apply(&json!({"kind": "event", "sequence": 5, "event": {"type": "message.updated", "payload": {"id": "m7", "text": "next"}}}));
        detail.apply(&json!({"kind": "event", "sequence": 6, "event": {"type": "turn-item.updated", "payload":
            {"id": "a7", "threadId": "t", "type": "assistant_message", "ordinal": 7, "runId": "r1", "messageId": "m7", "text": "", "textOmitted": true}}}));
        assert_eq!(detail.items.last().unwrap().text(), "next");
    }

    #[test]
    fn updates_below_a_bounded_window_wait_for_their_page() {
        let mut detail = window(
            vec![row("u10", "user_message", 10, "r9", json!({})), row("a12", "assistant_message", 12, "r9", json!({}))],
            json!([{"id": "r9", "status": "completed", "ordinal": 9}, {"id": "r1", "status": "completed", "ordinal": 1}]),
        );
        let update = |sequence: u64, id: &str, ordinal: i64, run: &str| {
            json!({"kind": "event", "sequence": sequence, "event": {"type": "turn-item.updated", "payload":
                {"id": id, "threadId": "t", "type": "assistant_message", "ordinal": ordinal, "runId": run, "status": "completed"}}})
        };
        // An old run's item the window never held is history, not a new row.
        detail.apply(&update(11, "a3", 3, "r1"));
        assert_eq!(ids(&detail), ["u10", "a12"]);
        detail.apply(&update(12, "a13", 13, "r9"));
        assert_eq!(ids(&detail), ["u10", "a12", "a13"]);
        assert_eq!(detail.history.latest_local_turn_ordinal, Some(13));
        // A resumed stream replays what the projection holds.
        let revision = detail.revision;
        detail.apply(&update(12, "a14", 14, "r9"));
        assert_eq!(detail.revision, revision);
        assert_eq!(ids(&detail).len(), 3);
    }

    #[test]
    fn an_older_page_merges_ahead_of_the_window() {
        let mut detail = window(
            vec![row("u10", "user_message", 10, "r9", json!({})), row("a12", "assistant_message", 12, "r9", json!({"text": "live"}))],
            json!([{"id": "r9", "status": "completed", "ordinal": 9}, {"id": "r0", "status": "rolled_back", "ordinal": 0}]),
        );
        let page = Page::decode(json!({
            "items": [
                row("u1", "user_message", 1, "r1", json!({})),
                row("gone", "assistant_message", 2, "r0", json!({})),
                row("a2", "assistant_message", 3, "r1", json!({})),
                row("u10", "user_message", 10, "r9", json!({"text": "stale"})),
            ],
            "nextCursor": "c2", "hasMoreHistory": true, "snapshotSequence": 10,
        }));
        assert!(!page.starts_turn() || page.items.len() == 4);
        assert!(detail.merge_page(page, None));
        // A rolled-back run's rows stay out, and a row both hold keeps the live copy.
        assert_eq!(ids(&detail), ["u1", "a2", "u10", "a12"]);
        assert!(detail.items[2].raw.get("text").is_none());
        let next = detail.history.after_page(Some("c2".into()), true);
        assert!(next.expanded && next.partial());
    }

    #[test]
    fn a_page_brings_in_a_request_card_the_window_kept() {
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "snapshotSequence": 3, "hasMoreHistory": true, "historyCursor": "c1",
            "projection": {"thread": {"id": "t"},
                "visibleTurnItems": [row("u10", "user_message", 10, "r9", json!({}))],
                "turnItems": [row("u10", "user_message", 10, "r9", json!({}))["item"].clone(),
                              row("card", "approval_request", 2, "r1", json!({"requestId": "q", "status": "pending"}))["item"].clone()],
                "runs": [{"id": "r9", "status": "completed", "ordinal": 9}, {"id": "r1", "status": "waiting", "ordinal": 1}]}}));
        assert_eq!(detail.retained.len(), 1);
        let page = Page::decode(json!({"items": [row("card", "approval_request", 2, "r1", json!({"requestId": "q"}))],
            "nextCursor": null, "hasMoreHistory": false}));
        detail.merge_page(page, None);
        assert_eq!(ids(&detail), ["card", "u10"]);
        assert!(detail.retained.is_empty());
        // The held copy wins over the page's.
        assert_eq!(detail.items[0].status, "pending");
    }

    #[test]
    fn a_work_page_fills_its_collapsed_group() {
        let mut detail = window(
            vec![
                row("u1", "user_message", 1, "r1", json!({})),
                row("c2", "command_execution", 2, "r1", json!({"deferredWork": {"cursor": "w1", "itemCount": 3, "lastOrdinal": 4}})),
                row("a5", "assistant_message", 5, "r1", json!({})),
            ],
            json!([{"id": "r1", "status": "completed", "ordinal": 1}]),
        );
        let page = Page::decode(json!({"items": [
            row("c2", "command_execution", 2, "r1", json!({})),
            row("c3", "command_execution", 3, "r1", json!({})),
            row("c4", "command_execution", 4, "r1", json!({})),
            row("x9", "command_execution", 9, "r1", json!({})),
        ], "nextCursor": null, "hasMoreHistory": false}));
        assert!(detail.merge_page(page, Some(("c2", None))));
        assert_eq!(ids(&detail), ["u1", "c2", "c3", "c4", "a5"]);
        assert!(detail.items[1].raw.get("deferredWork").is_none());
    }
}
