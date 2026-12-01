//! Provider-native workflows, after `packages/client-runtime/src/state/subagentRuntime.ts`: a
//! coordinator subagent whose child thread runs a workflow script, the agents it starts in
//! phases, and the block that opens the coordinator's thread with that script.

use super::{str_field, timestamp_ms};
use crate::i18n::{t, t_with};
use serde_json::Value;
use std::collections::BTreeMap;

/// One agent of a workflow, or its coordinator (`RuntimeSubagent`).
#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub id: String,
    pub title: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
    pub status: String,
    pub progress: Option<String>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub agent_index: Option<i64>,
    pub phase_index: Option<i64>,
    pub phase_title: Option<String>,
    pub child_thread_id: Option<String>,
    pub started_ms: Option<i64>,
    pub completed_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseState {
    Pending,
    Running,
    Done,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Phase {
    pub index: i64,
    pub title: String,
    pub members: Vec<Member>,
    pub state: PhaseState,
    pub settled: usize,
}

/// `SubagentWorkflowGroup`: the coordinator, its phases and the agents outside any phase.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub workflow: Member,
    /// `workflow.name`, which the lineage row is titled by.
    pub workflow_name: Option<String>,
    pub phases: Vec<Phase>,
    pub unphased: Vec<Member>,
}

impl Group {
    pub fn members(&self) -> impl Iterator<Item = &Member> {
        self.phases.iter().flat_map(|p| &p.members).chain(&self.unphased)
    }
}

/// `isTerminalSubagentStatus`.
pub fn is_terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled" | "interrupted")
}

/// `isOrchestrationV2WorkActive`.
fn is_active(status: &str) -> bool {
    matches!(status, "pending" | "running" | "waiting")
}

/// `promptTitle`.
pub fn prompt_title(prompt: &str) -> String {
    if prompt.encode_utf16().count() <= 80 {
        return prompt.to_owned();
    }
    let units: Vec<u16> = prompt.encode_utf16().collect();
    let mut end = 77;
    if (0xd800..=0xdbff).contains(&units[end - 1]) && (0xdc00..=0xdfff).contains(&units[end]) {
        end -= 1;
    }
    format!("{}...", String::from_utf16_lossy(&units[..end]))
}

fn text(value: &Value, key: &str) -> Option<String> {
    str_field(value, key).map(str::to_owned)
}

/// The workflow group a coordinator subagent record describes (`projectedSubagentsToRuntime`
/// for one record, then `deriveWorkflowGroups`). `None` for a subagent that runs no workflow.
pub fn group(subagent: &Value) -> Option<Group> {
    let workflow = subagent.get("workflow").filter(|w| w.is_object())?;
    let status = str_field(subagent, "status").unwrap_or("pending").to_owned();
    let coordinator = Member {
        id: text(subagent, "id")?,
        title: text(subagent, "title").unwrap_or_else(|| prompt_title(str_field(subagent, "prompt").unwrap_or(""))),
        model: text(subagent, "model"),
        effort: None,
        speed: None,
        error: (status == "failed").then(|| text(subagent, "result")).flatten(),
        status,
        progress: text(subagent, "progress"),
        result: text(subagent, "result"),
        agent_index: None,
        phase_index: None,
        phase_title: None,
        child_thread_id: text(subagent, "childThreadId"),
        started_ms: timestamp_ms(str_field(subagent, "startedAt")),
        completed_ms: timestamp_ms(str_field(subagent, "completedAt")),
    };
    let int = |value: &Value, key: &str| value.get(key).and_then(Value::as_i64);
    let members: Vec<Member> = workflow
        .get("agents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|agent| {
            let state = str_field(agent, "state").unwrap_or("queued");
            let status = if matches!(state, "queued" | "running") && is_terminal(&coordinator.status) {
                coordinator.status.clone()
            } else if state == "queued" {
                "pending".to_owned()
            } else {
                state.to_owned()
            };
            let failed = status == "failed";
            let started_ms = int(agent, "startedAt");
            let completed_ms = if is_terminal(&status) {
                int(agent, "completedAt")
                    .or_else(|| Some(started_ms? + int(agent, "durationMs")?))
                    .or(coordinator.completed_ms)
            } else {
                None
            };
            let result = text(agent, "result");
            Member {
                id: format!("{}:agent:{}", coordinator.id, int(agent, "index").unwrap_or(0)),
                title: text(agent, "label").unwrap_or_default(),
                model: text(agent, "model"),
                effort: text(agent, "effort"),
                speed: text(agent, "speed"),
                progress: text(agent, "prompt"),
                result: if failed { None } else { result.clone() },
                error: if failed { result } else { None },
                status,
                agent_index: int(agent, "index"),
                phase_index: int(agent, "phaseIndex"),
                phase_title: text(agent, "phaseTitle"),
                child_thread_id: text(agent, "childThreadId"),
                started_ms,
                completed_ms,
            }
        })
        .collect();
    // Union, not either/or: the declared plan lags the members, because the provider only admits
    // a phase once something in it starts. Members seed the titles; declared ones overwrite them.
    let mut titles: BTreeMap<i64, String> = BTreeMap::new();
    for member in &members {
        let Some(index) = member.phase_index else { continue };
        let title = member
            .phase_title
            .clone()
            .or_else(|| titles.get(&index).cloned())
            .unwrap_or_else(|| format!("Phase {}", index + 1));
        titles.insert(index, title);
    }
    for phase in workflow.get("phases").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(index), Some(title)) = (int(phase, "index"), text(phase, "title")) {
            titles.insert(index, title);
        }
    }
    let by_agent = |list: &mut Vec<Member>| list.sort_by_key(|m| m.agent_index.unwrap_or(0));
    let phases = titles
        .into_iter()
        .map(|(index, title)| {
            let mut members: Vec<Member> =
                members.iter().filter(|m| m.phase_index == Some(index)).cloned().collect();
            by_agent(&mut members);
            // Idle members count as active: a resumable member has not finished the phase.
            let active = members.iter().any(|m| is_active(&m.status) || m.status == "idle");
            let settled = members.iter().filter(|m| is_terminal(&m.status)).count();
            let state = if members.is_empty() {
                PhaseState::Pending
            } else if active {
                PhaseState::Running
            } else {
                PhaseState::Done
            };
            Phase { index, title, members, state, settled }
        })
        .collect();
    let mut unphased: Vec<Member> = members.iter().filter(|m| m.phase_index.is_none()).cloned().collect();
    by_agent(&mut unphased);
    Some(Group {
        workflow: coordinator,
        workflow_name: text(workflow, "name"),
        phases,
        unphased,
    })
}

/// `WORKFLOW_SCRIPT_START`: optional `//` and `/* */` comments, then `export const meta`.
fn starts_workflow_script(text: &str) -> bool {
    let mut rest = text.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("//") {
            let end = after
                .find(['\r', '\n', '\u{2028}', '\u{2029}'])
                .map_or(after.len(), |at| at + after[at..].chars().next().map_or(0, char::len_utf8));
            rest = after[end..].trim_start();
        } else if let Some(after) = rest.strip_prefix("/*") {
            let Some(end) = after.find("*/") else { return false };
            rest = after[end + 2..].trim_start();
        } else {
            break;
        }
    }
    let mut words = ["export", "const", "meta"].into_iter().peekable();
    while let Some(word) = words.next() {
        let Some(after) = rest.strip_prefix(word) else { return false };
        if words.peek().is_some() {
            let trimmed = after.trim_start();
            if trimmed.len() == after.len() {
                return false;
            }
            rest = trimmed;
        } else {
            // `\b`: the next char is not a word character.
            return after
                .chars()
                .next()
                .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        }
    }
    false
}

/// `isWorkflowScriptMessage`: servers mark every subagent prompt; only threads recorded before
/// the mark fall back to the text.
pub fn is_workflow_script(message: &Value) -> bool {
    str_field(message, "role").is_none_or(|r| r == "user")
        && message
            .get("workflowScript")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| starts_workflow_script(str_field(message, "text").unwrap_or("")))
}

/// `isProviderNativeSubagentThread`.
pub fn is_provider_native_subagent(thread: &Value) -> bool {
    thread.pointer("/lineage/relationshipToParent").and_then(Value::as_str) == Some("subagent")
        && str_field(thread, "creationSource") == Some("provider")
}

/// `workflowOpeningParentThreadId`: the parent whose subagent rows describe this thread's
/// workflow, when the thread opens with a workflow script.
pub fn opening_parent(thread: &Value, first_user_message: Option<&Value>) -> Option<String> {
    if !is_provider_native_subagent(thread) || !is_workflow_script(first_user_message?) {
        return None;
    }
    thread
        .pointer("/lineage/parentThreadId")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// `WorkflowOpening`.
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    pub message_id: String,
    pub script: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub driver: Option<String>,
    pub provider_instance_id: Option<String>,
    /// `None` until the parent's coordinator row is loaded.
    pub group: Option<Group>,
}

/// `resolveWorkflowOpening`: a workflow coordinator's thread opens with its script, shown as the
/// workflow's plan. `parent_subagents` is the parent projection's subagents, if loaded.
pub fn opening(
    thread: &Value,
    first_user_message: Option<&Value>,
    parent_subagents: Option<&[Value]>,
) -> Option<Opening> {
    if !is_provider_native_subagent(thread) {
        return None;
    }
    let first = first_user_message?;
    let id = str_field(thread, "id");
    let coordinator = parent_subagents
        .and_then(|list| list.iter().find(|s| str_field(s, "childThreadId") == id && id.is_some()));
    if first.get("workflowScript").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let workflow = coordinator.and_then(|c| c.get("workflow")).filter(|w| w.is_object());
    if workflow.is_none() && !is_workflow_script(first) {
        return None;
    }
    Some(Opening {
        message_id: text(first, "id")?,
        script: text(first, "text").unwrap_or_default(),
        name: workflow.and_then(|w| text(w, "name")),
        description: coordinator.and_then(|c| text(c, "title")),
        driver: coordinator.and_then(|c| text(c, "driver")),
        provider_instance_id: coordinator.and_then(|c| text(c, "providerInstanceId")),
        group: workflow.and(coordinator).and_then(group),
    })
}

/// `workflowOpeningHeadline`: the workflow, what it does, and how its agents stand.
pub struct Headline {
    pub title: String,
    pub description: Option<String>,
    pub agents: Option<String>,
}

pub fn headline(opening: &Opening) -> Headline {
    let title = opening
        .name
        .clone()
        .or_else(|| opening.description.clone())
        .unwrap_or_else(|| "Workflow".into());
    let members: Vec<&Member> = opening.group.iter().flat_map(Group::members).collect();
    let mut counts: Vec<(&str, usize)> = vec![("working", 0), ("done", 0), ("failed", 0), ("stopped", 0)];
    for member in &members {
        let key = if !is_terminal(&member.status) {
            "working"
        } else if member.status == "completed" {
            "done"
        } else if member.status == "failed" {
            "failed"
        } else {
            "stopped"
        };
        if let Some(count) = counts.iter_mut().find(|(k, _)| *k == key) {
            count.1 += 1;
        }
    }
    let agents = (!members.is_empty()).then(|| {
        let total = if members.len() == 1 {
            "1 agent".to_owned()
        } else {
            format!("{} agents", members.len())
        };
        std::iter::once(total)
            .chain(
                counts
                    .iter()
                    .filter(|(_, n)| *n > 0)
                    .map(|(key, n)| format!("{n} {key}")),
            )
            .collect::<Vec<_>>()
            .join(" · ")
    });
    Headline {
        description: opening.description.clone().filter(|d| *d != title),
        title,
        agents,
    }
}

/// `ProviderSubagentStatus`.
#[derive(Clone, Debug, PartialEq)]
pub struct SubagentStatus {
    pub status: String,
    pub started_ms: Option<i64>,
    pub completed_ms: Option<i64>,
}

/// `deriveProviderSubagentStatus`: a provider-native subagent thread never gets app runs; its
/// work is a runless root turn whose status follows the subagent.
pub fn provider_subagent_status(detail: &super::thread::ThreadDetail) -> Option<SubagentStatus> {
    if !is_provider_native_subagent(&detail.thread) {
        return None;
    }
    let node = detail.entities.nodes.iter().rev().find(|node| {
        str_field(node, "kind") == Some("root_turn") && node.get("runId").is_none_or(Value::is_null)
    })?;
    Some(SubagentStatus {
        status: str_field(node, "status").unwrap_or("pending").to_owned(),
        started_ms: timestamp_ms(str_field(node, "startedAt")),
        completed_ms: timestamp_ms(str_field(node, "completedAt")),
    })
}

/// Whether the status line still counts up.
pub fn status_live(status: Option<&SubagentStatus>) -> bool {
    status.is_some_and(|s| is_active(&s.status))
}

/// `formatProviderSubagentStatus`.
pub fn format_status(status: Option<&SubagentStatus>, now_ms: i64) -> String {
    let Some(status) = status else {
        return t("Starting");
    };
    let label = match status.status.as_str() {
        "idle" => t("Idle"),
        "pending" | "running" => t("Working"),
        "waiting" => t("Waiting"),
        "completed" => t("Completed"),
        "interrupted" => t("Interrupted"),
        "failed" => t("Failed"),
        _ => t("Cancelled"),
    };
    let live = is_active(&status.status);
    if !live && status.status != "completed" {
        return label;
    }
    let end = if live { Some(now_ms) } else { status.completed_ms };
    let (Some(start), Some(end)) = (status.started_ms, end) else {
        return label;
    };
    let elapsed = super::timeline::format_duration(((end - start) / 1_000 * 1_000).max(1_000));
    let args = [("label", label.as_str()), ("elapsed", elapsed.as_str())];
    if live {
        t_with("{label} {elapsed}", &args)
    } else {
        t_with("{label} in {elapsed}", &args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn coordinator() -> Value {
        json!({
            "id": "node-1", "childThreadId": "child", "title": "Review the parser", "status": "running",
            "driver": "claudeAgent", "providerInstanceId": "claude", "prompt": "p",
            "startedAt": "2026-01-01T00:00:00Z", "completedAt": null,
            "workflow": {
                "name": "review",
                "phases": [{"index": 0, "title": "Read"}],
                "agents": [
                    {"index": 1, "label": "Second", "state": "completed", "phaseIndex": 0, "startedAt": 1000, "durationMs": 500},
                    {"index": 0, "label": "First", "state": "running", "phaseIndex": 0, "model": "opus", "effort": "high"},
                    {"index": 2, "label": "Later", "state": "queued", "phaseIndex": 1, "phaseTitle": "Write"},
                    {"index": 3, "label": "Loose", "state": "failed", "result": "boom"},
                ],
            },
        })
    }

    #[test]
    fn a_coordinator_groups_its_agents_by_phase() {
        let group = group(&coordinator()).unwrap();
        assert_eq!(group.workflow_name.as_deref(), Some("review"));
        assert_eq!(group.phases.len(), 2);
        let read = &group.phases[0];
        assert_eq!(read.title, "Read");
        assert_eq!(read.members.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["First", "Second"]);
        assert_eq!(read.state, PhaseState::Running);
        assert_eq!(read.settled, 1);
        assert_eq!(read.members[1].completed_ms, Some(1500));
        assert_eq!(group.phases[1].title, "Write");
        assert_eq!(group.phases[1].members[0].status, "pending");
        assert_eq!(group.unphased[0].error.as_deref(), Some("boom"));
        assert_eq!(group.unphased[0].result, None);
        assert_eq!(read.members[0].effort.as_deref(), Some("high"));
    }

    #[test]
    fn a_stopped_coordinator_stops_its_queued_agents() {
        let mut stopped = coordinator();
        stopped["status"] = json!("cancelled");
        let group = group(&stopped).unwrap();
        assert_eq!(group.phases[1].members[0].status, "cancelled");
        assert_eq!(group.phases[0].members[0].status, "cancelled");
    }

    #[test]
    fn workflow_scripts_open_with_their_meta() {
        assert!(starts_workflow_script("// a\n/* b */\n  export const meta = {}"));
        assert!(starts_workflow_script("export   const\nmeta={"));
        assert!(!starts_workflow_script("export const metadata = 1"));
        assert!(!starts_workflow_script("/* unclosed export const meta"));
        assert!(!starts_workflow_script("Please review the parser"));
        assert!(is_workflow_script(&json!({"role": "user", "text": "hi", "workflowScript": true})));
        assert!(!is_workflow_script(&json!({"role": "user", "text": "export const meta", "workflowScript": false})));
    }

    #[test]
    fn the_opening_names_the_workflow_and_counts_its_agents() {
        let thread = json!({"id": "child", "creationSource": "provider",
            "lineage": {"relationshipToParent": "subagent", "parentThreadId": "parent"}});
        let first = json!({"id": "m1", "role": "user", "text": "export const meta = {}", "workflowScript": true});
        assert_eq!(opening_parent(&thread, Some(&first)).as_deref(), Some("parent"));
        let unloaded = opening(&thread, Some(&first), None).unwrap();
        assert_eq!(headline(&unloaded).title, "Workflow");
        assert!(unloaded.group.is_none());
        let parent = [coordinator()];
        let loaded = opening(&thread, Some(&first), Some(&parent)).unwrap();
        let line = headline(&loaded);
        assert_eq!(line.title, "review");
        assert_eq!(line.description.as_deref(), Some("Review the parser"));
        assert_eq!(line.agents.as_deref(), Some("4 agents · 2 working · 1 done · 1 failed"));
        assert_eq!(loaded.driver.as_deref(), Some("claudeAgent"));
        let ordinary = json!({"id": "child", "creationSource": "user", "lineage": {"relationshipToParent": "subagent"}});
        assert!(opening(&ordinary, Some(&first), Some(&parent)).is_none());
    }

    #[test]
    fn a_subagent_thread_reads_its_status_from_the_runless_root_turn() {
        let mut detail = crate::model::thread::ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "projection": {
            "thread": {"id": "c", "creationSource": "provider", "lineage": {"relationshipToParent": "subagent"}},
            "nodes": [
                {"id": "n0", "kind": "root_turn", "runId": "r", "status": "completed"},
                {"id": "n1", "kind": "root_turn", "runId": null, "status": "running", "startedAt": "2026-01-01T00:00:00Z"},
            ],
        }}));
        let status = provider_subagent_status(&detail).unwrap();
        assert_eq!(status.status, "running");
        let start = status.started_ms.unwrap();
        assert_eq!(format_status(Some(&status), start + 12_400), "Working 12s");
        assert_eq!(format_status(None, 0), "Starting");
        detail.apply(&json!({"kind": "event", "event": {"type": "node.updated", "payload":
            {"id": "n1", "kind": "root_turn", "runId": null, "status": "completed",
             "startedAt": "2026-01-01T00:00:00Z", "completedAt": "2026-01-01T00:01:03Z"}}}));
        let done = provider_subagent_status(&detail).unwrap();
        assert_eq!(format_status(Some(&done), 0), "Completed in 1m 3s");
        assert!(!status_live(Some(&done)));
    }

    #[test]
    fn long_prompts_title_at_eighty_units() {
        let long = "a".repeat(100);
        assert_eq!(prompt_title(&long), format!("{}...", "a".repeat(77)));
        assert_eq!(prompt_title("short"), "short");
    }
}
