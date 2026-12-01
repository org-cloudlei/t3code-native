//! `OrchestrationV2Command` payloads for `orchestration.dispatchCommand`, and the other RPC
//! inputs, as the web builds them in `packages/client-runtime/src/operations/commands.ts`.

use crate::client::new_id;
use serde_json::{Value, json};

fn thread_command(kind: &str, thread_id: &str) -> Value {
    json!({"type": kind, "commandId": new_id(), "threadId": thread_id})
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        base.extend(extra.clone());
    }
    base
}

/// `forkThreadFromRun`: a new thread with the source's history up to and including `run_id`.
pub fn fork_from_run(source_thread_id: &str, target_thread_id: &str, run_id: &str, title: &str) -> Value {
    json!({
        "type": "thread.fork",
        "commandId": new_id(),
        "createdBy": "user",
        "creationSource": "web",
        "sourceThreadId": source_thread_id,
        "targetThreadId": target_thread_id,
        "sourcePoint": {"type": "run", "runId": run_id},
        "title": title,
    })
}

pub fn settle(thread_id: &str) -> Value {
    thread_command("thread.settle", thread_id)
}

/// The undo of a settle: restores the Active anchor the settle cleared (`restoreUnsettledAt`).
pub fn unsettle_restoring(thread_id: &str, unsettled_at: Option<&str>) -> Value {
    with(
        thread_command("thread.unsettle", thread_id),
        json!({"reason": "user", "restoreUnsettledAt": unsettled_at}),
    )
}

pub fn pin_at(thread_id: &str, order_key: Option<&str>) -> Value {
    match order_key {
        Some(key) => with(thread_command("thread.pin", thread_id), json!({"orderKey": key})),
        None => pin(thread_id),
    }
}

pub fn unsettle(thread_id: &str) -> Value {
    with(
        thread_command("thread.unsettle", thread_id),
        json!({"reason": "user"}),
    )
}

pub fn pin(thread_id: &str) -> Value {
    thread_command("thread.pin", thread_id)
}

/// `reorderPinnedThread`: a new place among the pinned threads.
pub fn reorder_pin(thread_id: &str, order_key: &str) -> Value {
    with(
        thread_command("thread.pin.reorder", thread_id),
        json!({"orderKey": order_key}),
    )
}

/// `reorderActiveThread`: a new place among the Active threads.
pub fn reorder_active(thread_id: &str, order_key: &str) -> Value {
    with(
        thread_command("thread.active.reorder", thread_id),
        json!({"orderKey": order_key}),
    )
}

pub fn unpin(thread_id: &str) -> Value {
    thread_command("thread.unpin", thread_id)
}

pub fn snooze(thread_id: &str, until: &str) -> Value {
    with(
        thread_command("thread.snooze", thread_id),
        json!({"snoozedUntil": until}),
    )
}

pub fn unsnooze(thread_id: &str) -> Value {
    with(
        thread_command("thread.unsnooze", thread_id),
        json!({"reason": "user"}),
    )
}

pub fn archive(thread_id: &str) -> Value {
    thread_command("thread.archive", thread_id)
}

pub fn unarchive(thread_id: &str) -> Value {
    thread_command("thread.unarchive", thread_id)
}

pub fn delete(thread_id: &str) -> Value {
    thread_command("thread.delete", thread_id)
}

pub fn rename(thread_id: &str, title: &str) -> Value {
    with(
        thread_command("thread.metadata.update", thread_id),
        json!({"title": title.trim()}),
    )
}

pub fn regenerate_title(thread_id: &str) -> Value {
    with(
        thread_command("thread.metadata.update", thread_id),
        json!({"regenerateTitle": true}),
    )
}

/// `setThreadAutoSettle`: `false` keeps the thread out of auto-settle whatever the settings say.
pub fn set_auto_settle(thread_id: &str, enabled: bool) -> Value {
    with(
        thread_command("thread.auto-settle.set", thread_id),
        json!({"enabled": enabled}),
    )
}

pub fn mark_unread(thread_id: &str) -> Value {
    thread_command("thread.mark-unread", thread_id)
}

pub fn visit(thread_id: &str, visited_at: &str, opened: bool) -> Value {
    let mut command = with(
        thread_command("thread.visit", thread_id),
        json!({"visitedAt": visited_at}),
    );
    if opened {
        command["opened"] = json!(true);
    }
    command
}

/// A palette pick: the open records the query, so the thread ranks first for it next time.
pub fn visit_picked(thread_id: &str, visited_at: &str, query: &str) -> Value {
    with(
        visit(thread_id, visited_at, true),
        json!({"searchQuery": query}),
    )
}

/// How a follow-up joins a live run (`resolveComposerDispatchMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchMode {
    Auto,
    Queue,
    Steer,
}

/// `ATTACHMENT_ONLY_BOOTSTRAP_PROMPT`: the text a message with attachments and no words sends.
pub const ATTACHMENT_ONLY_PROMPT: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

fn message_text<'a>(text: &'a str, attachments: &[Value]) -> &'a str {
    if text.is_empty() && !attachments.is_empty() {
        ATTACHMENT_ONLY_PROMPT
    } else {
        text
    }
}

/// `message.dispatch`. `attachments` are uploaded `ChatAttachment` records; `fresh_context` is
/// `/clear`'s armed fresh session.
pub fn send_message(
    thread_id: &str,
    text: &str,
    attachments: &[Value],
    mode: DispatchMode,
    model_selection: Option<&Value>,
    fresh_context: bool,
) -> Value {
    let mut command = json!({
        "type": "message.dispatch",
        "commandId": new_id(),
        "createdBy": "user",
        "creationSource": "web",
        "threadId": thread_id,
        "messageId": new_id(),
        "text": message_text(text, attachments),
        "attachments": attachments,
    });
    match mode {
        DispatchMode::Auto => {
            command["deliveryIntent"] = json!("auto");
            command["dispatchMode"] = json!({"type": "start_immediately"});
        }
        DispatchMode::Steer => {
            command["deliveryIntent"] = json!("steer");
            command["dispatchMode"] = json!({"type": "start_immediately"});
        }
        DispatchMode::Queue => command["dispatchMode"] = json!({"type": "queue_after_active"}),
    }
    if let Some(selection) = model_selection {
        command["modelSelection"] = selection.clone();
    }
    if fresh_context {
        command["freshContext"] = json!(true);
    }
    command
}

/// `attachments.createUploadUrl` input; images name their type by leaving it out.
pub fn attachment_upload(file: bool, name: &str, mime_type: &str, size_bytes: u64) -> Value {
    let mut input = json!({"name": name, "mimeType": mime_type, "sizeBytes": size_bytes});
    if file {
        input["type"] = json!("file");
    }
    input
}

/// The `ChatAttachment` a message references once its bytes are uploaded
/// (`getUploadedAttachments`).
pub fn uploaded_attachment(
    file: bool,
    attachment_id: &str,
    name: &str,
    mime_type: &str,
    size_bytes: u64,
) -> Value {
    json!({
        "type": if file { "file" } else { "image" },
        "id": attachment_id,
        "name": name,
        "mimeType": mime_type,
        "sizeBytes": size_bytes,
    })
}

/// `deriveThreadTitleSeed`: the first line cut to 50 characters, else what is attached, else
/// "New thread".
pub fn title_seed(text: &str, attachments: &[Value]) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let truncate = |line: &str| {
        let mut seed: String = line.chars().take(50).collect();
        if line.chars().count() > 50 {
            seed = seed.trim_end().to_owned() + "…";
        }
        seed
    };
    if !line.is_empty() {
        return truncate(line);
    }
    let kind = |a: &Value| a.get("type").and_then(Value::as_str).map(str::to_owned);
    match attachments.iter().filter(|a| kind(a).as_deref() == Some("image")).count() {
        0 => {}
        1 => return crate::i18n::t("Attached image"),
        _ => return crate::i18n::t("Attached images"),
    }
    let name = attachments
        .first()
        .and_then(|a| a.get("name").and_then(Value::as_str))
        .map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    if !name.is_empty() {
        return truncate(&crate::i18n::t_with("File: {name}", &[("name", &name)]));
    }
    crate::i18n::t("New thread")

}

/// `orchestration.launchThread` input for a draft's first message.
pub fn launch_thread(
    project_id: &str,
    text: &str,
    attachments: &[Value],
    model_selection: &Value,
    runtime_mode: &str,
    strategy: Value,
) -> Value {
    json!({
        "commandId": new_id(),
        "creationSource": "web",
        "threadId": new_id(),
        "projectId": project_id,
        "title": title_seed(text, attachments),
        "generateTitle": true,
        "modelSelection": model_selection,
        "runtimeMode": runtime_mode,
        "interactionMode": "default",
        "workspaceStrategy": strategy,
        "initialMessage": {
            "messageId": new_id(),
            "text": message_text(text, attachments),
            "attachments": attachments,
        },
    })
}

/// `thread.stop` when the server advertises it, else `run.interrupt` holding the queue.
pub fn stop(thread_id: &str, run_id: Option<&str>, thread_stop: bool) -> Value {
    match run_id {
        Some(run_id) if !thread_stop => with(
            thread_command("run.interrupt", thread_id),
            json!({"runId": run_id, "holdQueue": true}),
        ),
        _ => thread_command("thread.stop", thread_id),
    }
}

pub fn respond_approval(thread_id: &str, request_id: &str, decision: &str) -> Value {
    with(
        thread_command("runtime-request.respond", thread_id),
        json!({"requestId": request_id, "decision": decision}),
    )
}

pub fn decline_with_feedback(thread_id: &str, request_id: &str, feedback: &str) -> Value {
    with(
        thread_command("runtime-request.respond", thread_id),
        json!({"requestId": request_id, "decision": "decline", "feedback": feedback}),
    )
}

pub fn respond_answers(thread_id: &str, request_id: &str, answers: Value) -> Value {
    with(
        thread_command("runtime-request.respond", thread_id),
        json!({"requestId": request_id, "answers": answers}),
    )
}

pub fn dismiss_question(thread_id: &str, request_id: &str) -> Value {
    with(
        thread_command("thread.user-input.dismiss", thread_id),
        json!({"requestId": request_id}),
    )
}

pub fn set_runtime_mode(thread_id: &str, mode: &str) -> Value {
    with(
        thread_command("thread.runtime-mode.set", thread_id),
        json!({"runtimeMode": mode}),
    )
}

pub fn set_model(thread_id: &str, selection: &Value) -> Value {
    with(
        thread_command("thread.model-selection.set", thread_id),
        json!({"modelSelection": selection}),
    )
}

pub fn cancel_queued(thread_id: &str, run_id: &str) -> Value {
    with(
        thread_command("queued-run.cancel", thread_id),
        json!({"runId": run_id}),
    )
}

pub fn promote_queued(thread_id: &str, queued_run_id: &str, target_run_id: &str) -> Value {
    with(
        thread_command("queued-message.promote-to-steer", thread_id),
        json!({"queuedRunId": queued_run_id, "targetRunId": target_run_id}),
    )
}

/// `projects.mutate` input that adds a folder as a project.
pub fn create_project(workspace_root: &str) -> Value {
    let title = std::path::Path::new(workspace_root.trim_end_matches(['/', '\\']))
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| workspace_root.to_owned());
    json!({
        "type": "project.create",
        "commandId": new_id(),
        "projectId": new_id(),
        "title": title,
        "workspaceRoot": workspace_root,
        "createWorkspaceRootIfMissing": false,
        "defaultModelSelection": null,
    })
}

/// `projects.mutate` input that pins or unpins a project.
pub fn set_project_pinned(project_id: &str, pinned: bool) -> Value {
    json!({
        "type": "project.update",
        "commandId": new_id(),
        "projectId": project_id,
        "pinned": pinned,
    })
}

/// `serializeComposerFileLink` from `packages/shared/src/composerTrigger.ts`: a mention is a
/// markdown link labeled with the file's basename.
pub fn file_link(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let label: String = base
        .chars()
        .map(|c| match c {
            '[' => "&#91;".to_owned(),
            ']' => "&#93;".to_owned(),
            '\\' | '*' | '_' | '~' | '&' => format!("\\{c}"),
            c => c.to_string(),
        })
        .collect();
    format!("[{label}]({})", file_link_destination(path))
}

/// The link destination `file_link` writes: `encodeMarkdownLinkDestination`, with `./` before a
/// relative path the parser would read as a URI scheme.
pub fn file_link_destination(path: &str) -> String {
    let mut destination = String::new();
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b'/'
            | b'!'
            | b'*'
            | b'\''
            | b','
            | b';'
            | b':'
            | b'@'
            | b'='
            | b'+'
            | b'$' => destination.push(byte as char),
            other => destination.push_str(&format!("%{other:02X}")),
        }
    }
    let rooted =
        path.starts_with('/') || path.get(1..3) == Some(":/") || path.get(1..3) == Some(":\\");
    let scheme_like = path.split_once(':').is_some_and(|(head, _)| {
        !head.is_empty()
            && head
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    let prefix = if !rooted && scheme_like { "./" } else { "" };
    format!("{prefix}{destination}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_modes_match_the_web() {
        let auto = send_message("t", "hi", &[], DispatchMode::Auto, None, false);
        assert_eq!(auto["deliveryIntent"], "auto");
        assert_eq!(auto["dispatchMode"]["type"], "start_immediately");
        assert!(auto.get("freshContext").is_none());
        let queue = send_message("t", "hi", &[], DispatchMode::Queue, None, false);
        assert!(queue.get("deliveryIntent").is_none());
        assert_eq!(queue["dispatchMode"]["type"], "queue_after_active");
        let steer = send_message("t", "hi", &[], DispatchMode::Steer, None, true);
        assert_eq!(steer["deliveryIntent"], "steer");
        assert_eq!(steer["freshContext"], true);
    }

    #[test]
    fn attachments_ride_along_like_the_web() {
        let upload = attachment_upload(true, "notes.pdf", "application/pdf", 12);
        assert_eq!(upload, json!({"type": "file", "name": "notes.pdf", "mimeType": "application/pdf", "sizeBytes": 12}));
        assert!(attachment_upload(false, "a.png", "image/png", 3).get("type").is_none());
        let image = uploaded_attachment(false, "pending-1", "a.png", "image/png", 3);
        assert_eq!(image["type"], "image");
        assert_eq!(image["id"], "pending-1");
        let sent = send_message("t", "", std::slice::from_ref(&image), DispatchMode::Auto, None, false);
        assert_eq!(sent["text"], ATTACHMENT_ONLY_PROMPT);
        assert_eq!(sent["attachments"][0]["sizeBytes"], 3);
        let launch = launch_thread("p", "", &[image], &json!({}), "full-access", json!({"type": "root"}));
        assert_eq!(launch["title"], "Attached image");
        assert_eq!(launch["initialMessage"]["attachments"][0]["name"], "a.png");
        assert_eq!(launch["initialMessage"]["text"], ATTACHMENT_ONLY_PROMPT);
    }

    #[test]
    fn title_seed_truncates() {
        assert_eq!(title_seed("  \nFix it\nmore", &[]), "Fix it");
        assert_eq!(title_seed("", &[]), "New thread");
        assert_eq!(title_seed(&"x".repeat(60), &[]).chars().count(), 51);
        let file = uploaded_attachment(true, "a", "notes.pdf", "application/pdf", 1);
        assert_eq!(title_seed("", &[file]), "File: notes.pdf");
    }

    #[test]
    fn stop_prefers_thread_stop() {
        assert_eq!(stop("t", Some("r"), true)["type"], "thread.stop");
        let interrupt = stop("t", Some("r"), false);
        assert_eq!(interrupt["type"], "run.interrupt");
        assert_eq!(interrupt["holdQueue"], true);
    }

    #[test]
    fn file_links_match_the_web() {
        assert_eq!(file_link("src/a b.ts"), "[a b.ts](src/a%20b.ts)");
        assert_eq!(
            file_link("docs/read_me.md"),
            "[read\\_me.md](docs/read_me.md)"
        );
        assert_eq!(file_link("c:notes"), "[c:notes](./c:notes)");
    }

    #[test]
    fn thread_menu_commands_match_the_web() {
        let auto_settle = set_auto_settle("t", false);
        assert_eq!(auto_settle["type"], "thread.auto-settle.set");
        assert_eq!(auto_settle["threadId"], "t");
        assert_eq!(auto_settle["enabled"], false);
        assert!(auto_settle["commandId"].is_string());
        let regenerate = regenerate_title("t");
        assert_eq!(regenerate["type"], "thread.metadata.update");
        assert_eq!(regenerate["regenerateTitle"], true);
        assert!(regenerate.get("title").is_none());
        assert_eq!(mark_unread("t")["type"], "thread.mark-unread");
        let snoozed = snooze("t", "2026-12-02T10:00:00.000Z");
        assert_eq!(snoozed["snoozedUntil"], "2026-12-02T10:00:00.000Z");
        assert_eq!(unsnooze("t")["reason"], "user");
    }

    #[test]
    fn project_title_comes_from_folder() {
        assert_eq!(create_project("/home/me/my-repo/")["title"], "my-repo");
    }
}
