//! "Edit from here": which sent messages can rewind the thread to before them, and the checkpoint
//! each one rewinds to (`session-logic.ts`'s `deriveRevertTurnCountByUserMessageId` and
//! `findRevertCheckpoint`, `ChatView.logic.ts`'s `deriveAvailableRevertTurnCounts`).

use super::str_field;
use super::thread::ThreadDetail;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// `isRewindableCheckpoint`: a missing or failed snapshot still pins a conversation position.
fn rewindable(checkpoint: &Value) -> bool {
    str_field(checkpoint, "status") != Some("stale")
}

/// `repositoryCheckpointScopeIds`: scopes of a task folder's repositories, never the timeline.
fn repository_scopes(detail: &ThreadDetail) -> HashSet<&str> {
    detail
        .entities
        .checkpoint_scopes
        .iter()
        .filter(|scope| scope.get("repositoryPath").is_some_and(Value::is_string))
        .filter_map(|scope| str_field(scope, "id"))
        .collect()
}

/// `findRevertCheckpoint`: the thread's own checkpoint at `turn_count`, its start for zero.
pub fn find_checkpoint(detail: &ThreadDetail, turn_count: i64) -> Option<&Value> {
    let repositories = repository_scopes(detail);
    detail.entities.checkpoints.iter().rev().find(|checkpoint| {
        let ordinal = checkpoint.get("appRunOrdinal").and_then(Value::as_i64);
        !str_field(checkpoint, "scopeId").is_some_and(|id| repositories.contains(id))
            && rewindable(checkpoint)
            && if turn_count == 0 {
                checkpoint.get("ordinalWithinScope").and_then(Value::as_i64) == Some(0)
                    && ordinal.is_none()
            } else {
                ordinal == Some(turn_count)
            }
    })
}

/// `deriveAvailableRevertTurnCounts`: the turns the provider conversation can go back to.
fn available_turn_counts(detail: &ThreadDetail) -> HashSet<i64> {
    let mut available = HashSet::new();
    let entities = &detail.entities;
    let active = detail.thread.get("activeProviderThreadId");
    let Some(provider_thread) = entities
        .provider_threads
        .iter()
        .find(|t| t.get("id").is_some() && t.get("id") == active)
    else {
        return available;
    };
    let session = provider_thread
        .get("providerSessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let instance = detail
        .thread
        .pointer("/modelSelection/instanceId")
        .and_then(Value::as_str);
    if session.is_none() || str_field(provider_thread, "providerInstanceId") != instance {
        return available;
    }
    available.insert(0);
    let mut latest_by_attempt: HashMap<&str, &Value> = HashMap::new();
    for turn in &entities.provider_turns {
        let Some(attempt) = str_field(turn, "runAttemptId") else {
            continue;
        };
        let ordinal = |t: &Value| t.get("ordinal").and_then(Value::as_i64).unwrap_or(0);
        if latest_by_attempt
            .get(attempt)
            .is_none_or(|latest| ordinal(turn) > ordinal(latest))
        {
            latest_by_attempt.insert(attempt, turn);
        }
    }
    for run in &detail.runs {
        let Some(attempt_id) = str_field(&run.raw, "activeAttemptId") else {
            continue;
        };
        let attempt = entities
            .attempts
            .iter()
            .find(|a| str_field(a, "id") == Some(attempt_id));
        let turn = latest_by_attempt.get(attempt_id).copied().or_else(|| {
            let id = attempt.and_then(|a| str_field(a, "providerTurnId"))?;
            entities
                .provider_turns
                .iter()
                .find(|t| str_field(t, "id") == Some(id))
        });
        // A ready file checkpoint alone cannot restore the provider conversation.
        if turn.and_then(|t| t.get("providerThreadId")) == provider_thread.get("id") {
            available.insert(run.ordinal);
        }
    }
    available
}

/// `deriveUnsettledRunId`: the running run, else the latest one until it has settled.
fn unsettled_run(detail: &ThreadDetail) -> Option<&str> {
    if let Some(run) = detail.active_run() {
        return Some(&run.id);
    }
    let latest = detail.runs.iter().max_by_key(|r| r.ordinal)?;
    let settled = latest.completed_ms().is_some()
        && !matches!(latest.status.as_str(), "running" | "starting" | "waiting");
    (!settled).then_some(latest.id.as_str())
}

/// `deriveRevertTurnCountByUserMessageId`, by turn item id: the turn count each sent message
/// rewinds to, which is the checkpoint of the run before its own.
pub fn turn_counts(detail: &ThreadDetail) -> HashMap<String, i64> {
    let mut by_item = HashMap::new();
    if detail.entities.checkpoints.is_empty() {
        return by_item;
    }
    let turn_count_by_run: HashMap<&str, i64> = detail
        .entities
        .checkpoints
        .iter()
        .filter(|c| rewindable(c))
        .filter_map(|c| {
            Some((
                str_field(c, "runId")?,
                c.get("appRunOrdinal").and_then(Value::as_i64)?,
            ))
        })
        .collect();
    // A bounded window cannot tell its first run is the thread's start.
    let start_available = !detail.history.has_more && find_checkpoint(detail, 0).is_some();
    let available = available_turn_counts(detail);
    let unsettled = unsettled_run(detail);
    let mut targets: HashMap<&str, Option<i64>> = HashMap::new();
    let mut previous: Option<&str> = None;
    for item in &detail.items {
        // Inherited history belongs to the source thread, not this thread's checkpoints.
        if !item.local || !detail.visible(item) {
            continue;
        }
        let message = matches!(item.kind.as_str(), "user_message" | "assistant_message");
        if !message && item.kind != "notification" {
            continue;
        }
        let Some(run) = item.run_id.as_deref() else {
            continue;
        };
        if !targets.contains_key(run) {
            let target = match previous {
                None => start_available.then_some(0),
                Some(previous) => turn_count_by_run.get(previous).copied(),
            };
            targets.insert(run, target);
            previous = Some(run);
        }
        if item.kind != "user_message" || Some(run) == unsettled {
            continue;
        }
        if !matches!(item.str("inputIntent"), Some("turn_start" | "queued_turn")) {
            continue;
        }
        if let Some(target) = targets.get(run).copied().flatten()
            && available.contains(&target)
        {
            by_item.insert(item.id.clone(), target);
        }
    }
    by_item
}

/// What "Revert files too" can restore (`rewindFileRestore`): every file from a ready snapshot.
/// The server refuses file restore outside an isolated worktree.
pub fn restores_files(detail: &ThreadDetail, turn_count: i64, worktree: bool) -> bool {
    worktree
        && find_checkpoint(detail, turn_count)
            .is_some_and(|c| str_field(c, "status") == Some("ready"))
}

#[cfg(test)]
mod tests {
    use super::{restores_files, turn_counts};
    use crate::model::thread::ThreadDetail;
    use serde_json::{Value, json};

    fn item(id: &str, kind: &str, ordinal: i64, run: &str) -> Value {
        json!({"visibility": "local", "item": {"id": id, "type": kind, "ordinal": ordinal, "status": "completed", "runId": run, "inputIntent": "turn_start"}})
    }

    #[test]
    fn a_message_rewinds_to_the_run_before_it() {
        let runs = json!([
            {"id": "r1", "status": "completed", "ordinal": 1, "activeAttemptId": "a1", "completedAt": "2026-01-01T00:00:01Z"},
            {"id": "r2", "status": "completed", "ordinal": 2, "activeAttemptId": "a2", "completedAt": "2026-01-01T00:00:02Z"},
        ]);
        let checkpoints = json!([
            {"id": "c0", "scopeId": "s", "status": "ready", "ordinalWithinScope": 0, "appRunOrdinal": null, "runId": null},
            {"id": "c1", "scopeId": "s", "status": "ready", "ordinalWithinScope": 1, "appRunOrdinal": 1, "runId": "r1"},
            {"id": "c2", "scopeId": "s", "status": "missing", "ordinalWithinScope": 2, "appRunOrdinal": 2, "runId": "r2"},
        ]);
        let provider = json!({
            "providerThreads": [{"id": "pt", "providerSessionId": "ps", "providerInstanceId": "codex"}],
            "providerTurns": [
                {"id": "t1", "runAttemptId": "a1", "ordinal": 1, "providerThreadId": "pt"},
                {"id": "t2", "runAttemptId": "a2", "ordinal": 2, "providerThreadId": "pt"},
            ],
        });
        let items = vec![
            item("u1", "user_message", 1, "r1"),
            item("m1", "assistant_message", 2, "r1"),
            item("u2", "user_message", 3, "r2"),
        ];
        let mut projection = json!({
            "thread": {"id": "t", "activeProviderThreadId": "pt", "modelSelection": {"instanceId": "codex"}},
            "visibleTurnItems": items,
            "runs": runs,
            "checkpoints": checkpoints,
        });
        projection["providerThreads"] = provider["providerThreads"].clone();
        projection["providerTurns"] = provider["providerTurns"].clone();
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "projection": projection}));
        let counts = turn_counts(&detail);
        assert_eq!(counts.get("u1"), Some(&0));
        assert_eq!(counts.get("u2"), Some(&1));
        assert!(restores_files(&detail, 1, true));
        assert!(!restores_files(&detail, 1, false));
        assert!(!restores_files(&detail, 2, true));
        // A bounded window's first run need not be the thread's first, so it cannot rewind to
        // the start.
        let mut window = ThreadDetail::default();
        window.apply(&json!({"kind": "snapshot", "hasMoreHistory": true, "historyCursor": "c", "projection": projection}));
        let counts = turn_counts(&window);
        assert_eq!(counts.get("u1"), None);
        assert_eq!(counts.get("u2"), Some(&1));
    }
}
