//! "Resume thread": an empty composer on a thread whose latest run was interrupted, stopped
//! on a usage limit, or whose queue is held (`canResume` in `ChatView.tsx`,
//! `threadExecution.ts`, `useComposerResume.ts`).

use super::ComposerView;
use crate::model::thread::ThreadDetail;
use crate::state::Route;
use serde_json::{Value, json};

/// What a resume does: continue a run, release the held queue, or both.
pub(super) struct Resume {
    pub run_id: Option<String>,
    pub held_queue: bool,
}

/// `resumableRunId`: the latest run that ran, when it was interrupted or a usage limit stopped
/// it, unless its provider cannot resume natively.
fn resumable_run(detail: &ThreadDetail, last_error_class: Option<&str>) -> Option<String> {
    let run = super::suggestion::latest_executed(&detail.runs)?;
    let resumable = match run.status.as_str() {
        "interrupted" => true,
        "failed" if last_error_class == Some("usage_limit") => {
            let root = run.raw.get("rootNodeId").and_then(Value::as_str);
            detail
                .items
                .iter()
                .rev()
                .filter(|i| i.kind == "error" && i.run_id.as_deref() == Some(run.id.as_str()))
                .find(|i| root.is_none() || i.str("nodeId") == root)
                .and_then(|i| i.raw.pointer("/failure/class").and_then(Value::as_str))
                == Some("usage_limit")
        }
        _ => false,
    };
    let no_native_resume = detail
        .entities
        .provider_sessions
        .iter()
        .rev()
        .find(|s| s.get("providerThreadId") == run.raw.get("providerThreadId"))
        .and_then(|s| s.pointer("/capabilities/turns/supportsNativeResume"))
        .and_then(Value::as_bool)
        == Some(false);
    (resumable && !no_native_resume).then(|| run.id.clone())
}

/// `canResume`: a resumable run with nothing pending, or a held queue.
pub(super) fn resume_state(detail: &ThreadDetail, last_error_class: Option<&str>) -> Option<Resume> {
    let held_queue = detail.runs.iter().any(|r| {
        r.status == "queued" && r.raw.get("queueHeld").and_then(Value::as_bool) == Some(true)
    });
    match resumable_run(detail, last_error_class) {
        None => held_queue.then_some(Resume {
            run_id: None,
            held_queue,
        }),
        Some(run_id) => detail
            .pending_requests()
            .is_empty()
            .then_some(Resume {
                run_id: Some(run_id),
                held_queue,
            }),
    }
}

impl ComposerView {
    /// `showResumeAction`: the thread can resume and the draft holds nothing of the user's.
    pub(super) fn resume(&self, cx: &gpui_kit::App) -> Option<Resume> {
        let Route::Thread(thread_id) = self.route(cx) else {
            return None;
        };
        let draft_empty = self.input.read(cx).value().trim().is_empty()
            && self.route_attachments().is_empty()
            && self
                .thread_contexts
                .get(&self.route_key)
                .is_none_or(Vec::is_empty)
            && !self.replies.contains_key(&self.route_key);
        if !draft_empty || self.send_held.is_some() {
            return None;
        }
        let shell = &self.stores.shell.read(cx).shell;
        let class = shell.thread(&thread_id).and_then(|t| t.last_error_class.as_deref());
        resume_state(&self.thread.read(cx).detail, class)
    }

    /// `onResume`: continue the run with the fallback text, then release a held queue.
    pub(super) fn resume_thread(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let Route::Thread(thread_id) = self.route(cx) else {
            return;
        };
        let Some(resume) = self.resume(cx) else {
            return;
        };
        let stores = self.stores.clone();
        if let Some(run_id) = &resume.run_id {
            let detail = &self.thread.read(cx).detail;
            let choice = self.choices.remove(&self.route_key).unwrap_or_default();
            if let Some(mode) = choice.runtime_mode.filter(|m| m != detail.runtime_mode()) {
                stores.dispatch(crate::commands::set_runtime_mode(&thread_id, &mode));
            }
            let mut command = json!({
                "type": "message.dispatch",
                "commandId": crate::client::new_id(),
                "createdBy": "user",
                "creationSource": "web",
                "threadId": thread_id,
                "messageId": crate::client::new_id(),
                "manualContinuationOfRunId": run_id,
                "text": "Continue where you left off.",
                "attachments": [],
                "dispatchMode": {"type": "start_immediately"},
            });
            if let Some(model) = choice.model.filter(|m| Some(m) != detail.model_selection()) {
                command["modelSelection"] = model;
            }
            stores.dispatch(command);
        }
        if resume.held_queue {
            stores.dispatch(json!({
                "type": "queue.resume",
                "commandId": crate::client::new_id(),
                "threadId": thread_id,
            }));
        }
        self.usage_panel = None;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::resume_state;
    use crate::model::thread::ThreadDetail;
    use serde_json::{Value, json};

    fn detail(runs: Value, requests: Value) -> ThreadDetail {
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
            "thread": {}, "visibleTurnItems": [], "runs": runs, "runtimeRequests": requests}}));
        detail
    }

    #[test]
    fn an_interrupted_run_resumes_unless_a_request_waits() {
        let runs = json!([{"id": "r1", "ordinal": 1, "status": "interrupted",
            "startedAt": "2026-11-30T09:00:00Z", "completedAt": "2026-11-30T09:01:00Z"}]);
        let state = resume_state(&detail(runs.clone(), json!([])), None).unwrap();
        assert_eq!(state.run_id.as_deref(), Some("r1"));
        assert!(!state.held_queue);
        let pending = json!([{"id": "q", "kind": "command", "status": "pending"}]);
        assert!(resume_state(&detail(runs, pending), None).is_none());
    }

    #[test]
    fn a_completed_run_needs_a_held_queue_to_resume() {
        let completed = json!({"id": "r1", "ordinal": 1, "status": "completed",
            "startedAt": "2026-11-30T09:00:00Z", "completedAt": "2026-11-30T09:01:00Z"});
        assert!(resume_state(&detail(json!([completed.clone()]), json!([])), None).is_none());
        let held = json!({"id": "r2", "ordinal": 2, "status": "queued", "queueHeld": true});
        let state = resume_state(&detail(json!([completed, held]), json!([])), None).unwrap();
        assert!(state.run_id.is_none() && state.held_queue);
    }
}
