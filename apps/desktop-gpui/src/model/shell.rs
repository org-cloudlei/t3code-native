//! The shell stream (`OrchestrationV2ShellStreamItem`) and the sidebar's sections, statuses and
//! sort orders from `apps/web/src/components/Sidebar.tsx`, `Sidebar.logic.ts` and
//! `packages/client-runtime/src/state/{threadInbox,threadSort}.ts`.

use super::{decode, decode_list, upsert};
use crate::i18n::{number, t, t_ctx, t_ctx_with};
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub title: String,
    /// The environment that holds it; not on the wire, set as its shell is applied.
    #[serde(skip)]
    pub environment_id: crate::environment::EnvId,
    /// `RepositoryIdentity`, which groups clones of one repository across environments.
    #[serde(default)]
    pub repository_identity: Option<Value>,
    #[serde(default)]
    pub workspace_root: String,
    #[serde(default)]
    pub default_model_selection: Option<Value>,
    /// `ProjectScript`s.
    #[serde(default)]
    pub scripts: Vec<Value>,
    #[serde(default)]
    pub archived_at: Option<String>,
    /// Set by servers that mark the workspace for threads without a project.
    #[serde(default)]
    pub is_scratch: Option<bool>,
    #[serde(default)]
    pub pinned_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    /// `ProjectIconOverride` and the chosen favicon file, which Settings > Projects edits.
    #[serde(default)]
    pub project_icon: Option<Value>,
    #[serde(default)]
    pub favicon_path: Option<String>,
    /// `ProjectTrackedFolders`: other repositories the project's threads reach.
    #[serde(default)]
    pub tracked_folders: Vec<Value>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadShell {
    pub id: String,
    pub project_id: String,
    /// The environment that holds it; not on the wire, set as its shell is applied.
    #[serde(skip)]
    pub environment_id: crate::environment::EnvId,
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub latest_user_message_at: Option<String>,
    #[serde(default)]
    pub latest_user_authored_message_at: Option<String>,
    #[serde(default)]
    pub latest_run_id: Option<String>,
    #[serde(default)]
    pub latest_run_requested_at: Option<String>,
    #[serde(default)]
    pub latest_run_started_at: Option<String>,
    #[serde(default)]
    pub latest_run_completed_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub last_visited_at: Option<String>,
    #[serde(default)]
    pub pinned_at: Option<String>,
    #[serde(default)]
    pub settled_at: Option<String>,
    #[serde(default)]
    pub unsettled_at: Option<String>,
    #[serde(default)]
    pub settled_override: Option<String>,
    #[serde(default)]
    pub snoozed_until: Option<String>,
    #[serde(default)]
    pub snoozed_at: Option<String>,
    #[serde(default)]
    pub pin_order_key: Option<String>,
    /// A manual place among the Active threads (`activeOrderKey`), set by dragging one.
    #[serde(default)]
    pub active_order_key: Option<String>,
    #[serde(default)]
    pub auto_settle_disabled_at: Option<String>,
    #[serde(default)]
    pub title_regeneration: Option<Value>,
    #[serde(default)]
    pub pending_runtime_request: Option<Value>,
    #[serde(default)]
    pub pending_guest_message_count: Option<u64>,
    #[serde(default)]
    pub blocked_on_thread_wait: Option<bool>,
    #[serde(default)]
    pub last_error_class: Option<String>,
    /// The failure's provider code (`subscription_sharing_usage_limit_exceeded`, ...).
    #[serde(default)]
    pub last_error_code: Option<String>,
    /// When a usage limit that stopped the latest run lifts.
    #[serde(default)]
    pub usage_limit_reset_at: Option<String>,
    /// `OrchestrationV2LimitRecovery`: `{runId, resetAt, autoResume, snooze?}`.
    #[serde(default)]
    pub limit_recovery: Option<Value>,
    #[serde(default)]
    pub goal: Option<Value>,
    #[serde(default)]
    pub opens: Option<Value>,
    #[serde(default)]
    pub pull_requests: Option<Vec<Value>>,
    #[serde(default)]
    pub linked_pull_request: Option<Value>,
    #[serde(default)]
    pub branch_pull_request: Option<Value>,
    #[serde(default)]
    pub issues: Option<Vec<Value>>,
    #[serde(default)]
    pub model_selection: Option<Value>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub provider_instance_history: Vec<String>,
    #[serde(default)]
    pub lineage: Lineage,
    /// `{type: "run", threadId, runId}` for a fork of a run.
    #[serde(default)]
    pub forked_from: Option<Value>,
    #[serde(default)]
    pub runtime_mode: Option<String>,
    /// The run doing work now, when it is not the latest (`null` when none is).
    #[serde(default)]
    pub activity_run_status: Option<String>,
    #[serde(default)]
    pub pending_background_tasks: Vec<BackgroundTask>,
    /// The latest run answers a background-work progress wake, like a Monitor line.
    #[serde(default)]
    pub latest_run_background_wake: Option<bool>,
    #[serde(default)]
    pub latest_run_stop_requested: Option<bool>,
    /// `OrchestrationV2DelegatedFrom`: the linked environment's thread that delegated this one.
    #[serde(default)]
    pub delegated_from: Option<Value>,
    /// `OrchestrationV2LinkOrigin`: the link this thread arrived through.
    #[serde(default)]
    pub link_origin: Option<Value>,
    /// `OrchestrationV2WorkflowOrigin`: the workflow run this thread is a step of.
    #[serde(default)]
    pub workflow_run: Option<Value>,
}

/// `OrchestrationV2PendingBackgroundTask`, the parts that decide whether it holds a run open.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct BackgroundTask {
    pub task_id: String,
    pub kind: String,
    pub awaited: Option<bool>,
    pub description: Option<String>,
    pub command: Option<String>,
    /// The turn item that runs it, when known; otherwise `native_item_id` names it.
    pub item_id: Option<String>,
    pub native_item_id: Option<String>,
    pub child_thread_id: Option<String>,
    /// The thread whose item it is, when not this one (a subagent's command).
    pub source_thread_id: Option<String>,
}

/// `OrchestrationV2AppThreadLineage`, the parts that decide where a thread is listed.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Lineage {
    pub parent_thread_id: Option<String>,
    pub relationship_to_parent: Option<String>,
    pub side_chat: Option<bool>,
    pub workflow_step: Option<bool>,
}

/// Sidebar sections in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Pinned,
    Active,
    Working,
    Snoozed,
    Settled,
}

impl Section {
    pub const ALL: [Section; 5] = [
        Section::Pinned,
        Section::Active,
        Section::Working,
        Section::Snoozed,
        Section::Settled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Section::Pinned => "Pinned",
            Section::Active => "Active",
            Section::Working => "Working",
            Section::Snoozed => "Snoozed",
            Section::Settled => "Settled",
        }
    }

    /// The shelf's header in the active language; [`Section::label`] stays English for ids.
    pub fn title(self) -> String {
        match self {
            Section::Pinned => t_ctx("Pinned", "sidebar section"),
            Section::Active => t_ctx("Active", "sidebar section"),
            Section::Working => t_ctx("Working", "sidebar section"),
            Section::Snoozed => t_ctx("Snoozed", "sidebar section"),
            Section::Settled => t_ctx("Settled", "sidebar section"),
        }
    }

    /// Pinned, Active and Working rows are 78px cards; the shelves below use slim rows.
    pub fn slim(self) -> bool {
        matches!(self, Section::Snoozed | Section::Settled)
    }

}

/// `SidebarThreadStatus` from `Sidebar.logic.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadStatus {
    Approval,
    Input,
    Request,
    Waiting,
    Preparing,
    Working,
    Limited,
    Failed,
    Ready,
}

/// The label a row shows instead of its time, by priority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStatus {
    SettingUp,
    Working,
    Goal,
    Waiting,
    Approval,
    Input,
    Request,
    Limited,
    Failed,
    Woke,
    Done,
}

impl RowStatus {
    pub fn label(self) -> String {
        match self {
            RowStatus::SettingUp => t("Setting up"),
            RowStatus::Working => t_ctx("Working", "thread status"),
            RowStatus::Goal => t_ctx("Goal", "thread status: working on a goal"),
            RowStatus::Waiting => t_ctx("Waiting", "thread status"),
            RowStatus::Approval => t_ctx("Approval", "thread status: needs approval"),
            RowStatus::Input => t_ctx("Input", "thread status: needs user input"),
            RowStatus::Request => t_ctx("Request", "thread status: guest request"),
            RowStatus::Limited => t_ctx("Limited", "thread status: usage limited"),
            RowStatus::Failed => t_ctx("Failed", "thread status"),
            RowStatus::Woke => t_ctx("Woke", "thread status: woke from snooze"),
            RowStatus::Done => t_ctx("Done", "thread status"),
        }
    }

}

fn ts(value: Option<&str>) -> i64 {
    value
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        .map(|d| d.timestamp_millis())
        .unwrap_or(0)
}

impl ThreadShell {
    /// `isListedThreadLineage`: subagents, side chats and workflow steps live inside their
    /// parent's view, never in thread lists.
    pub fn is_listed(&self) -> bool {
        self.lineage.relationship_to_parent.as_deref() != Some("subagent")
            && self.lineage.side_chat != Some(true)
            && self.lineage.workflow_step != Some(true)
    }

    /// `lineage.sideChat` with a parent: a side chat, which opens as a tab of its parent.
    pub fn side_chat_parent(&self) -> Option<&str> {
        self.lineage
            .parent_thread_id
            .as_deref()
            .filter(|_| self.lineage.side_chat == Some(true))
    }

    /// The thread a fork came from (`forkedFrom.threadId` for a run fork, else the lineage).
    pub fn parent_thread_id(&self) -> Option<&str> {
        match self.forked_from.as_ref() {
            Some(from) if from.get("type").and_then(Value::as_str) == Some("run") => {
                from.get("threadId").and_then(Value::as_str)
            }
            _ => self.lineage.parent_thread_id.as_deref(),
        }
    }

    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            "New thread"
        } else {
            &self.title
        }
    }

    pub fn pending_request_kind(&self) -> Option<&str> {
        self.pending_runtime_request
            .as_ref()?
            .get("kind")
            .and_then(Value::as_str)
    }

    /// `resolveSidebarThreadStatus`. The shell's `idle` status means no run is live.
    pub fn status(&self) -> ThreadStatus {
        match self.pending_request_kind() {
            Some("user_input") => return ThreadStatus::Input,
            Some(_) => return ThreadStatus::Approval,
            None => {}
        }
        if self.pending_guest_message_count.unwrap_or(0) > 0 {
            return ThreadStatus::Request;
        }
        match self.status.as_str() {
            "running" if self.blocked_on_thread_wait == Some(true) => ThreadStatus::Waiting,
            "preparing" => ThreadStatus::Preparing,
            "queued" | "starting" | "running" | "waiting" => ThreadStatus::Working,
            "failed" if self.last_error_class.as_deref() == Some("usage_limit") => {
                ThreadStatus::Limited
            }
            "failed" => ThreadStatus::Failed,
            _ => ThreadStatus::Ready,
        }
    }

    pub fn is_working(&self) -> bool {
        matches!(
            self.status(),
            ThreadStatus::Preparing | ThreadStatus::Working
        )
    }

    pub fn is_live(&self) -> bool {
        matches!(
            self.status.as_str(),
            "preparing" | "queued" | "starting" | "running" | "waiting"
        )
    }

    fn completed_at(&self) -> Option<&str> {
        self.latest_run_completed_at.as_deref().or_else(|| {
            matches!(self.status.as_str(), "idle" | "completed")
                .then_some(self.updated_at.as_deref())
                .flatten()
        })
    }

    /// `canMarkLatestRunUnread`: the server marks unread against the latest run's completion,
    /// which a stopped run never reads as.
    pub fn can_mark_unread(&self) -> bool {
        let terminal = matches!(
            self.status.as_str(),
            "idle" | "completed" | "failed" | "interrupted" | "cancelled"
        );
        let completed = self.latest_run_completed_at.is_some()
            || (terminal && self.updated_at.is_some());
        self.latest_run_id.is_some()
            && completed
            && !matches!(self.status.as_str(), "interrupted" | "cancelled")
            && !self.is_live()
    }

    /// `canSnooze`: a thread waiting on the user, or about to start a turn, would wake at once.
    pub fn can_snooze(&self, now_ms: i64) -> bool {
        if self
            .pending_request_kind()
            .is_some_and(|kind| kind != "user_input")
            || self.pending_guest_message_count.unwrap_or(0) > 0
            || matches!(self.status.as_str(), "preparing" | "queued" | "starting")
        {
            return false;
        }
        // `hasQueuedTurnStart`: a fresh message no run has picked up yet.
        let Some(message_at) = self
            .latest_user_message_at
            .as_deref()
            .map(|at| ts(Some(at)))
            .filter(|at| *at > 0 && (now_ms - at).abs() <= 2 * 60 * 1000)
        else {
            return true;
        };
        let run = [
            &self.latest_run_requested_at,
            &self.latest_run_started_at,
            &self.latest_run_completed_at,
        ];
        let queued = self.latest_run_id.is_none()
            || run
                .iter()
                .all(|at| at.as_deref().is_none_or(|at| ts(Some(at)) < message_at));
        !queued
    }

    /// `hasUnseenCompletion`: only a thread visited before can show Done.
    pub fn is_unread(&self) -> bool {
        let Some(visited) = self.last_visited_at.as_deref() else {
            return false;
        };
        matches!(self.status.as_str(), "idle" | "completed")
            && self
                .completed_at()
                .is_some_and(|completed| ts(Some(completed)) > ts(Some(visited)))
    }

    pub fn row_status(&self) -> Option<RowStatus> {
        Some(match self.status() {
            ThreadStatus::Preparing => RowStatus::SettingUp,
            ThreadStatus::Working
                if self
                    .goal
                    .as_ref()
                    .and_then(|g| g.get("status"))
                    .and_then(Value::as_str)
                    == Some("active") =>
            {
                RowStatus::Goal
            }
            ThreadStatus::Working => RowStatus::Working,
            ThreadStatus::Waiting => RowStatus::Waiting,
            ThreadStatus::Approval => RowStatus::Approval,
            ThreadStatus::Input => RowStatus::Input,
            ThreadStatus::Request => RowStatus::Request,
            ThreadStatus::Limited => RowStatus::Limited,
            ThreadStatus::Failed => RowStatus::Failed,
            ThreadStatus::Ready if self.is_woke() => RowStatus::Woke,
            ThreadStatus::Ready if self.is_unread() => RowStatus::Done,
            ThreadStatus::Ready => return None,
        })
    }

    /// `threadWokeAt`: a snooze that ran out after the last visit shows Woke until seen.
    pub fn is_woke(&self) -> bool {
        let Some(until) = self
            .snoozed_until
            .as_deref()
            .filter(|_| self.snoozed_at.is_some())
        else {
            return false;
        };
        let wake = ts(Some(until));
        wake <= chrono::Utc::now().timestamp_millis()
            && wake > ts(self.last_visited_at.as_deref())
            && self.settled_override.as_deref() != Some("settled")
    }

    /// `shouldRecedeSidebarThread`: settled-looking rows dim their title.
    pub fn recedes(&self, selected: bool) -> bool {
        if selected {
            return false;
        }
        match self.status() {
            ThreadStatus::Input | ThreadStatus::Request => false,
            ThreadStatus::Preparing | ThreadStatus::Working | ThreadStatus::Waiting => true,
            ThreadStatus::Ready | ThreadStatus::Approval => !self.is_unread() && !self.is_woke(),
            _ => false,
        }
    }

    pub fn activity_at(&self) -> Option<&str> {
        self.latest_run_completed_at
            .as_deref()
            .or(self.latest_user_message_at.as_deref())
            .or(self.updated_at.as_deref())
            .or(self.created_at.as_deref())
    }

    /// `resolveSidebarThreadSection`: snoozed, then settled, then pinned, then the inbox.
    pub fn section(&self, now_ms: i64) -> Section {
        self.section_with(now_ms, true)
    }

    pub fn section_with(&self, now_ms: i64, working_shelf: bool) -> Section {
        if ts(self.snoozed_until.as_deref()) > now_ms && !self.raised_hand() {
            Section::Snoozed
        } else if self.settled_override.as_deref() == Some("settled") {
            Section::Settled
        } else if self.pinned_at.is_some() {
            Section::Pinned
        } else if working_shelf && self.is_working() && self.pending_runtime_request.is_none() {
            Section::Working
        } else {
            Section::Active
        }
    }

    /// A snoozed thread that asks for the user wakes early (`threadRaisedHandWhileSnoozed`).
    fn raised_hand(&self) -> bool {
        self.pending_runtime_request.is_some() || self.pending_guest_message_count.unwrap_or(0) > 0
    }

    /// `sortInboxThreadsByReturn`'s anchor.
    pub fn returned_at(&self) -> i64 {
        ts(self.created_at.as_deref())
            .max(ts(self.unsettled_at.as_deref()))
            .max(ts(self.latest_run_requested_at.as_deref()))
            .max(ts(self.latest_run_completed_at.as_deref()))
    }

    /// `sortWorkingThreadsBySend`'s anchor.
    pub fn sent_at(&self) -> i64 {
        ts(self.latest_user_authored_message_at.as_deref())
            .max(ts(self.latest_run_requested_at.as_deref()))
            .max(ts(self.created_at.as_deref()))
    }
}

/// `now`, `{n}m`, `{n}h`, `{n}d` (`apps/web/src/timestampFormat.ts`).
pub fn relative_time(iso: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    // `RelativeTimeLabel` reads the clock to the minute (`useNowMinute`).
    let now_ms = now.timestamp_millis().div_euclid(60_000) * 60_000;
    let minutes = (now_ms - at.timestamp_millis()).max(0) / 60_000;
    // `compactSidebarTimeLabel`.
    match minutes {
        0 => t_ctx("now", "relative time"),
        1..=59 => t_ctx_with("{count}m", "minutes, abbreviated", &[("count", &number(minutes))]),
        60..=1439 => t_ctx_with("{count}h", "hours, abbreviated", &[("count", &number(minutes / 60))]),
        _ => t_ctx_with("{count}d", "days, abbreviated", &[("count", &number(minutes / 1440))]),
    }

}

/// How the inbox orders its threads: `sortInboxThreadsByReturn` with the Working shelf,
/// `sortActiveThreadsByOrderKey` without it, and `sortWorkingThreadsBySend` in project folders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveSort {
    Return,
    OrderKey,
    Send,
}

/// Each section's order: pinned by order key, then newest created; the inbox by `sort`; Working
/// by the user's last send; Snoozed by wake time; Settled newest settled first.
pub fn sort_section<T: std::borrow::Borrow<ThreadShell>>(
    section: Section,
    threads: &mut [T],
    sort: ActiveSort,
) {
    let by_id = |a: &ThreadShell, b: &ThreadShell| a.id.cmp(&b.id);
    match section {
        // `sortPinnedThreadsForSidebar`: arranged keys first, then newest created.
        Section::Pinned => threads.sort_by(|a, b| {
            let (a, b) = (a.borrow(), b.borrow());
            match (&a.pin_order_key, &b.pin_order_key) {
                (Some(x), Some(y)) => x.cmp(y).then_with(|| by_id(a, b)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => ts(b.created_at.as_deref())
                    .cmp(&ts(a.created_at.as_deref()))
                    .then_with(|| by_id(a, b)),
            }
        }),
        Section::Active => match sort {
            ActiveSort::Return => threads.sort_by(|a, b| {
                let (a, b) = (a.borrow(), b.borrow());
                b.returned_at().cmp(&a.returned_at()).then_with(|| by_id(a, b))
            }),
            ActiveSort::OrderKey => threads.sort_by_cached_key(|t| {
                let t = t.borrow();
                (active_thread_sort_key(t), t.id.clone())
            }),
            ActiveSort::Send => threads.sort_by(|a, b| {
                let (a, b) = (a.borrow(), b.borrow());
                b.sent_at().cmp(&a.sent_at()).then_with(|| by_id(a, b))
            }),
        },
        Section::Working => threads.sort_by(|a, b| {
            let (a, b) = (a.borrow(), b.borrow());
            b.sent_at().cmp(&a.sent_at()).then_with(|| by_id(a, b))
        }),
        Section::Snoozed => threads.sort_by_key(|t| ts(t.borrow().snoozed_until.as_deref())),
        Section::Settled => threads.sort_by(|a, b| {
            let (a, b) = (a.borrow(), b.borrow());
            ts(b.settled_at.as_deref())
                .cmp(&ts(a.settled_at.as_deref()))
                .then_with(|| by_id(a, b))
        }),
    }
}

const IMPLIED_KEY_WIDTH: usize = 10;
/// `26 ** IMPLIED_KEY_WIDTH - 1`.
const IMPLIED_KEY_MAX_MS: i64 = 141_167_095_653_375;

/// `activeThreadSortKey`: an arranged thread's key, else one implied by its anchor time, newest
/// first, in the tier (`0`) ahead of every arranged key. A move then writes only the moved thread.
pub fn active_thread_sort_key(thread: &ThreadShell) -> String {
    if let Some(key) = &thread.active_order_key {
        return key.clone();
    }
    let anchor = ts(thread.created_at.as_deref()).max(ts(thread.unsettled_at.as_deref()));
    let mut value = IMPLIED_KEY_MAX_MS - anchor.clamp(0, IMPLIED_KEY_MAX_MS);
    let mut digits = [b'a'; IMPLIED_KEY_WIDTH];
    for slot in digits.iter_mut().rev() {
        *slot = b'a' + (value % 26) as u8;
        value /= 26;
    }
    // A trailing "a" leaves no room to place a thread directly above this one.
    format!("0{}n", String::from_utf8_lossy(&digits))
}

#[derive(Default)]
pub struct Shell {
    /// Every connected environment's projects and threads, each tagged with its environment.
    pub projects: Vec<Project>,
    pub threads: Vec<ThreadShell>,
    /// The cut the server applied when it left older settled threads out.
    pub older_settled: Option<Value>,
    pub sequence: u64,
    /// The environment `older_settled` and `sequence` describe: the app's main one.
    pub main: crate::environment::EnvId,
}

impl Shell {
    /// Applies one `OrchestrationV2ShellStreamItem` from the main environment.
    pub fn apply(&mut self, item: &Value) {
        let main = self.main.clone();
        self.apply_env(&main, item);
    }

    /// Applies one shell item from `env`. Its snapshot replaces only that environment's rows;
    /// the other kinds name rows by ids, which are unique across environments.
    pub fn apply_env(&mut self, env: &crate::environment::EnvId, item: &Value) {
        let main = *env == self.main;
        if main && let Some(sequence) = item.get("sequence").and_then(Value::as_u64) {
            self.sequence = self.sequence.max(sequence);
        }
        let projects = |value: Option<&Value>| {
            let mut projects: Vec<Project> = decode_list(value);
            for project in &mut projects {
                project.environment_id = env.clone();
            }
            projects
        };
        match item.get("kind").and_then(Value::as_str) {
            // A snapshot naming resolved roots only refreshes project metadata; its thread lists
            // are empty by design (`apps/server/src/orchestration-v2/ShellStream.ts`).
            Some("snapshot") if item.get("resolvedRepositoryIdentityRoots").is_some() => {
                for project in projects(item.pointer("/snapshot/projects")) {
                    upsert(&mut self.projects, project, |p| &p.id);
                }
            }
            Some("snapshot") => {
                let snapshot = item.get("snapshot");
                let fresh_projects = projects(snapshot.and_then(|s| s.get("projects")));
                let mut fresh_threads: Vec<ThreadShell> =
                    decode_list(snapshot.and_then(|s| s.get("threads")));
                for thread in &mut fresh_threads {
                    thread.environment_id = env.clone();
                }
                let alone = self.projects.iter().all(|p| &p.environment_id == env)
                    && self.threads.iter().all(|t| &t.environment_id == env);
                if alone {
                    self.projects = fresh_projects;
                    self.threads = fresh_threads;
                } else {
                    self.projects.retain(|p| &p.environment_id != env);
                    self.threads.retain(|t| &t.environment_id != env);
                    self.projects.extend(fresh_projects);
                    self.threads.extend(fresh_threads);
                }
                if main {
                    self.older_settled = snapshot.and_then(|s| s.get("olderSettled")).cloned();
                    if let Some(sequence) = snapshot
                        .and_then(|s| s.get("snapshotSequence"))
                        .and_then(Value::as_u64)
                    {
                        self.sequence = sequence;
                    }
                }
            }
            Some("project.updated") => {
                if let Some(mut project) = decode::<Project>(item.get("project")) {
                    project.environment_id = env.clone();
                    upsert(&mut self.projects, project, |p| &p.id);
                }
            }
            Some("project.removed") => {
                let id = item.get("projectId").and_then(Value::as_str);
                self.projects.retain(|p| Some(p.id.as_str()) != id);
            }
            Some("thread.updated") => {
                let Some(mut thread) = decode::<ThreadShell>(item.get("thread")) else {
                    return;
                };
                thread.environment_id = env.clone();
                if item.get("location").and_then(Value::as_str) == Some("archive") {
                    self.threads.retain(|t| t.id != thread.id);
                } else {
                    upsert(&mut self.threads, thread, |t| &t.id);
                }
            }
            Some("thread.removed") => {
                let id = item.get("threadId").and_then(Value::as_str);
                self.threads.retain(|t| Some(t.id.as_str()) != id);
            }
            _ => {}
        }
    }

    /// Drops an environment's rows, when it is switched off or removed.
    pub fn forget_env(&mut self, env: &crate::environment::EnvId) {
        self.projects.retain(|p| &p.environment_id != env);
        self.threads.retain(|t| &t.environment_id != env);
    }

    /// Rows from `orchestration.getOlderSettledThreads`, appended where the shell left off.
    pub fn add_older_settled(&mut self, threads: Vec<ThreadShell>) {
        for mut thread in threads {
            if !self.threads.iter().any(|t| t.id == thread.id) {
                thread.environment_id = self.main.clone();
                self.threads.push(thread);
            }
        }
    }

    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn thread(&self, id: &str) -> Option<&ThreadShell> {
        self.threads.iter().find(|t| t.id == id)
    }

    /// The project a new draft opens in: the most recently updated unarchived one.
    /// `IndexDraftLanding`'s most recent project (`sortScopedProjectsForSidebar` by
    /// `updated_at`): its latest thread's update, else its own; ties go to the title.
    pub fn default_project(&self) -> Option<&Project> {
        // `getLatestUserMessageTimestamp`: what the user last wrote, else when the thread began.
        let thread_stamp = |t: &ThreadShell| {
            [
                t.latest_user_authored_message_at.as_deref(),
                t.latest_user_message_at.as_deref(),
                t.created_at.as_deref(),
                t.updated_at.as_deref(),
            ]
            .into_iter()
            .flatten()
            .map(|at| ts(Some(at)))
            .find(|at| *at > 0)
            .unwrap_or(0)
        };
        let stamp = |project: &Project| {
            self.threads
                .iter()
                .filter(|t| t.project_id == project.id && t.is_listed())
                .map(thread_stamp)
                .max()
                .unwrap_or_else(|| ts(project.updated_at.as_deref().or(project.created_at.as_deref())))
        };
        self.projects
            .iter()
            .filter(|p| p.archived_at.is_none())
            .min_by(|a, b| stamp(b).cmp(&stamp(a)).then_with(|| a.title.cmp(&b.title)))
    }

    pub fn sections(&self, now_ms: i64) -> Vec<(Section, Vec<&ThreadShell>)> {
        self.sections_with(now_ms, true)
    }

    /// With the Working shelf the inbox sorts by return; without it, by each thread's order key.
    pub fn sections_with(
        &self,
        now_ms: i64,
        working_shelf: bool,
    ) -> Vec<(Section, Vec<&ThreadShell>)> {
        let sort = if working_shelf {
            ActiveSort::Return
        } else {
            ActiveSort::OrderKey
        };
        self.sections_sorted(now_ms, working_shelf, sort)
    }

    pub fn sections_sorted(
        &self,
        now_ms: i64,
        working_shelf: bool,
        sort: ActiveSort,
    ) -> Vec<(Section, Vec<&ThreadShell>)> {
        let mut buckets: [Vec<&ThreadShell>; 5] = Default::default();
        for thread in self.threads.iter().filter(|t| t.is_listed()) {
            let section = thread.section_with(now_ms, working_shelf);
            buckets[Section::ALL.iter().position(|s| *s == section).unwrap()].push(thread);
        }
        for (section, bucket) in Section::ALL.into_iter().zip(buckets.iter_mut()) {
            sort_section(section, bucket, sort);
        }
        Section::ALL.into_iter().zip(buckets).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn thread(id: &str, extra: Value) -> Value {
        let mut base = json!({"id": id, "projectId": "p", "title": id, "status": "idle", "createdAt": "2026-01-01T00:00:00Z"});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    fn ids(sections: &[(Section, Vec<&ThreadShell>)], section: Section) -> Vec<String> {
        sections
            .iter()
            .find(|(s, _)| *s == section)
            .map(|(_, t)| t.iter().map(|t| t.id.clone()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn shell_applies_snapshot_then_deltas() {
        let mut shell = Shell::default();
        shell.apply(&json!({"kind": "snapshot", "snapshot": {
            "projects": [{"id": "p", "title": "P", "workspaceRoot": "/p"}],
            "threads": [thread("a", json!({})), thread("b", json!({}))],
        }}));
        shell.apply(&json!({"kind": "thread.updated", "sequence": 2, "location": "archive", "thread": thread("a", json!({}))}));
        assert_eq!(shell.threads.len(), 1);
        shell.apply(&json!({"kind": "thread.removed", "sequence": 3, "location": "active", "threadId": "b"}));
        assert!(shell.threads.is_empty());
        assert_eq!(shell.sequence, 3);
    }

    #[test]
    fn each_environment_replaces_only_its_own_rows() {
        use crate::environment::EnvId;
        let snapshot = |project: &str, thread: &str| {
            json!({"kind": "snapshot", "snapshot": {
                "projects": [{"id": project, "title": project}],
                "threads": [{"id": thread, "projectId": project, "title": thread, "status": "idle"}],
            }})
        };
        let mut shell = Shell::default();
        let remote = EnvId::new("box");
        shell.apply(&snapshot("p1", "t1"));
        shell.apply_env(&remote, &snapshot("p2", "t2"));
        assert_eq!(shell.threads.len(), 2);
        assert_eq!(shell.thread("t2").unwrap().environment_id, remote);
        assert!(shell.thread("t1").unwrap().environment_id.is_primary());
        // A reconnect's snapshot from the remote leaves the primary's rows alone.
        shell.apply_env(&remote, &snapshot("p3", "t3"));
        assert!(shell.thread("t1").is_some() && shell.thread("t2").is_none());
        assert_eq!(shell.project("p3").unwrap().environment_id, remote);
        shell.apply_env(&remote, &json!({"kind": "thread.updated", "thread": {"id": "t4", "projectId": "p3", "title": "x", "status": "idle"}}));
        assert_eq!(shell.thread("t4").unwrap().environment_id, remote);
        shell.forget_env(&remote);
        assert_eq!(shell.threads.len(), 1);
        assert_eq!(shell.projects.len(), 1);
    }

    #[test]
    fn enrichment_snapshot_keeps_threads() {
        let mut shell = Shell::default();
        shell.apply(&json!({"kind": "snapshot", "snapshot": {
            "projects": [{"id": "p", "title": "P", "workspaceRoot": "/p"}],
            "threads": [thread("a", json!({}))],
        }}));
        shell.apply(
            &json!({"kind": "snapshot", "resolvedRepositoryIdentityRoots": ["/p"], "snapshot": {
                "projects": [{"id": "p", "title": "Renamed", "workspaceRoot": "/p"}],
                "threads": [],
            }}),
        );
        assert_eq!(shell.threads.len(), 1);
        assert_eq!(shell.projects[0].title, "Renamed");
    }

    #[test]
    fn sections_follow_thread_lifecycle_and_sort() {
        let mut shell = Shell::default();
        shell.apply(&json!({"kind": "snapshot", "snapshot": {"projects": [], "threads": [
            thread("pin", json!({"pinnedAt": "2026-01-01T00:00:00Z"})),
            thread("run", json!({"status": "running"})),
            thread("snz", json!({"snoozedUntil": "2099-01-01T00:00:00Z"})),
            thread("set-old", json!({"settledAt": "2026-01-01T00:00:00Z", "settledOverride": "settled"})),
            thread("set-new", json!({"settledAt": "2026-02-01T00:00:00Z", "settledOverride": "settled"})),
            thread("act-old", json!({})),
            thread("act-new", json!({"latestRunRequestedAt": "2026-03-01T00:00:00Z"})),
            thread("reopened", json!({"settledAt": "2026-01-01T00:00:00Z", "settledOverride": "active"})),
        ]}}));
        let now = ts(Some("2026-06-01T00:00:00Z"));
        let sections = shell.sections(now);
        assert_eq!(ids(&sections, Section::Pinned), ["pin"]);
        assert_eq!(
            ids(&sections, Section::Active),
            ["act-new", "act-old", "reopened"]
        );
        assert_eq!(ids(&sections, Section::Working), ["run"]);
        assert_eq!(ids(&sections, Section::Snoozed), ["snz"]);
        assert_eq!(ids(&sections, Section::Settled), ["set-new", "set-old"]);
    }

    #[test]
    fn done_needs_an_earlier_visit() {
        let never: ThreadShell = serde_json::from_value(thread(
            "a",
            json!({"latestRunCompletedAt": "2026-01-02T00:00:00Z"}),
        ))
        .unwrap();
        assert_eq!(never.row_status(), None);
        let seen_before: ThreadShell = serde_json::from_value(thread("a", json!({"latestRunCompletedAt": "2026-01-02T00:00:00Z", "lastVisitedAt": "2026-01-01T00:00:00Z"}))).unwrap();
        assert_eq!(seen_before.row_status(), Some(RowStatus::Done));
        assert!(!seen_before.recedes(false));
        let seen_after: ThreadShell = serde_json::from_value(thread("a", json!({"latestRunCompletedAt": "2026-01-02T00:00:00Z", "lastVisitedAt": "2026-01-03T00:00:00Z"}))).unwrap();
        assert_eq!(seen_after.row_status(), None);
        assert!(seen_after.recedes(false));
    }

    #[test]
    fn expired_snooze_wakes_until_visited() {
        let woke: ThreadShell = serde_json::from_value(thread("a", json!({
            "snoozedAt": "2026-01-01T00:00:00Z", "snoozedUntil": "2026-01-01T01:00:00Z", "lastVisitedAt": "2026-01-01T00:00:00Z"
        }))).unwrap();
        assert_eq!(woke.row_status(), Some(RowStatus::Woke));
        let seen: ThreadShell = serde_json::from_value(thread("a", json!({
            "snoozedAt": "2026-01-01T00:00:00Z", "snoozedUntil": "2026-01-01T01:00:00Z", "lastVisitedAt": "2026-01-01T02:00:00Z"
        }))).unwrap();
        assert_eq!(seen.row_status(), None);
    }

    #[test]
    fn pending_requests_outrank_run_status() {
        let input: ThreadShell = serde_json::from_value(thread(
            "a",
            json!({"status": "running", "pendingRuntimeRequest": {"kind": "user_input"}}),
        ))
        .unwrap();
        assert_eq!(input.row_status(), Some(RowStatus::Input));
        let approval: ThreadShell = serde_json::from_value(thread(
            "a",
            json!({"status": "waiting", "pendingRuntimeRequest": {"kind": "command"}}),
        ))
        .unwrap();
        assert_eq!(approval.row_status(), Some(RowStatus::Approval));
    }

    #[test]
    fn implied_active_keys_match_the_web() {
        let thread: ThreadShell = serde_json::from_value(thread("a", json!({}))).unwrap();
        assert_eq!(active_thread_sort_key(&thread), "0zrnzgwmctjn");
    }

    #[test]
    fn relative_time_matches_web_buckets() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-02T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(relative_time("2026-01-01T23:59:30Z", now), "now");
        assert_eq!(relative_time("2026-01-01T23:15:00Z", now), "45m");
        assert_eq!(relative_time("2026-01-01T21:00:00Z", now), "3h");
        assert_eq!(relative_time("2025-12-30T00:00:00Z", now), "3d");
    }
}
