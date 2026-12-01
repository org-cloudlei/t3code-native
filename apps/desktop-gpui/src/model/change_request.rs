//! One pull request as its detail panel reads it: the detail slice of
//! `packages/contracts/src/pullRequest.ts` (`PullRequestDetail`, `PullRequestActivity`,
//! `PullRequestChecks`, `PullRequestChangeBreakdown`), the presentation rules of the web's
//! `pullRequest/pullRequestPresentation.tsx` and `pullRequestDetail.logic.ts`, and the host
//! rules of `source-control-github`/`source-control-gitlab` the panel needs (terms, checkout
//! commands, profile and change request links).

use super::pull_requests::Label;
use crate::model::shell::ThreadShell;
use crate::i18n::{t, t_ctx, t_with};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

/// `PullRequestRef` without the environment, which is always this one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reference {
    pub project_id: String,
    pub host: Option<String>,
    pub repository: String,
    pub number: u64,
}

impl Reference {
    /// `pullRequestRefKey`: what the detail, activity and diff reads are cached under.
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}#{}",
            self.project_id,
            self.host.as_deref().unwrap_or("").to_lowercase(),
            self.repository.to_lowercase(),
            self.number
        )
    }

    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "projectId": self.project_id,
            "repository": self.repository,
            "number": self.number,
        });
        if let Some(host) = &self.host {
            value["host"] = json!(host);
        }
        value
    }

    /// The reference with more fields, such as an action's.
    pub fn with(&self, extra: Value) -> Value {
        let mut value = self.to_json();
        if let (Some(target), Value::Object(extra)) = (value.as_object_mut(), extra) {
            target.extend(extra);
        }
        value
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    #[serde(default)]
    pub is_bot: Option<bool>,
    pub login: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

impl Actor {
    /// The tooltip's name: `Name (@login)`, or the login.
    pub fn named(&self) -> String {
        match &self.name {
            Some(name) if !name.is_empty() && name != &self.login => {
                format!("{name} (@{})", self.login)
            }
            _ => self.login.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub required: Option<bool>,
    #[serde(default)]
    pub placeholder: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub content: String,
    pub count: u64,
    #[serde(default)]
    pub actors: Vec<String>,
    #[serde(default)]
    pub viewer_has_reacted: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: String,
    #[serde(default = "default_comment_kind")]
    pub kind: String,
    #[serde(default)]
    pub author: Option<Actor>,
    #[serde(default)]
    pub body: String,
    pub created_at: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub review_state: Option<String>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub can_edit: Option<bool>,
}

fn default_comment_kind() -> String {
    "issue-comment".into()
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadComment {
    pub id: String,
    #[serde(default)]
    pub author: Option<Actor>,
    #[serde(default)]
    pub body: String,
    pub created_at: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub can_edit: Option<bool>,
    #[serde(default)]
    pub review_url: Option<String>,
}

/// `PullRequestReviewThread`, or an overview thread with no path.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThread {
    pub id: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    #[serde(default)]
    pub side: Option<String>,
    #[serde(default)]
    pub is_resolved: bool,
    #[serde(default)]
    pub is_outdated: bool,
    #[serde(default)]
    pub comments: Vec<ThreadComment>,
    #[serde(default)]
    pub comment_count: Option<u64>,
    #[serde(default)]
    pub next_comments_cursor: Option<String>,
    #[serde(default)]
    pub can_resolve: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub oid: String,
    #[serde(default)]
    pub message_headline: String,
    pub committed_date: String,
    #[serde(default)]
    pub additions: Option<u64>,
    #[serde(default)]
    pub deletions: Option<u64>,
    #[serde(default)]
    pub changed_files: Option<u64>,
    #[serde(default)]
    pub authors: Vec<Actor>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewCapabilities {
    pub inline_comment: bool,
    pub range_comment: Option<bool>,
    pub reply: bool,
    pub resolve: bool,
    pub verdicts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewerCapabilities {
    pub request: bool,
    pub list_candidates: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub diff: bool,
    pub comment: bool,
    pub actions: Vec<String>,
    pub merge_methods: Vec<String>,
    pub delete_branch: Option<bool>,
    pub update_methods: Vec<String>,
    pub reactions: Option<bool>,
    pub viewed_files: Option<String>,
    pub review: ReviewCapabilities,
    pub reviewers: ReviewerCapabilities,
    pub edit: Option<EditCapabilities>,
    pub labels: Option<bool>,
    pub stacks: Option<bool>,
    pub stack_actions: Option<bool>,
    pub stack_auto_merge: Option<bool>,
    pub mentions: Option<bool>,
    pub reference_sigils: Vec<String>,
}

/// `PullRequestEditCapabilities`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EditCapabilities {
    pub change_request: bool,
    pub comment: bool,
    pub maintainer_edits: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ViewerPermissions {
    pub stack_rebase: Option<bool>,
    pub actions: Vec<String>,
    pub comment: bool,
    pub resolve: bool,
    pub verdicts: Vec<String>,
    pub request_reviewers: bool,
    pub update_methods: Vec<String>,
    pub labels: Option<bool>,
    pub edit_change_request: Option<bool>,
}

/// `PullRequestDetail` with the `PullRequestActivity` it is shown with (`PullRequestDetailView`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Detail {
    pub provider: String,
    pub capabilities: Capabilities,
    pub viewer_permissions: ViewerPermissions,
    pub project_id: String,
    pub project_title: String,
    pub workspace_root: String,
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub author: Option<Actor>,
    pub state: String,
    pub is_draft: bool,
    pub mergeability: String,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub head_branch: String,
    pub head_repository_name_with_owner: Option<String>,
    pub head_sha: Option<String>,
    pub base_branch: String,
    pub created_at: String,
    pub updated_at: String,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
    pub reviewers: Vec<Actor>,
    pub labels: Vec<Label>,
    pub checks: Vec<Check>,
    pub merge_capabilities: HashMap<String, bool>,
    pub viewer: Option<String>,
    pub auto_merge_enabled: Option<bool>,
    pub auto_merge_method: Option<String>,
    pub workflow_approvals_required: Option<u64>,
    pub visibility: Option<String>,
    pub base_comparison: Option<String>,
    pub behind_by: Option<u64>,
    pub observed_at: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Activity {
    pub author: Option<Actor>,
    pub reviewers: Option<Vec<Actor>>,
    pub comments: Vec<Comment>,
    pub comment_count: u64,
    pub comments_truncated: bool,
    pub review_threads: Vec<ReviewThread>,
    pub review_threads_truncated: Option<bool>,
    pub overview_threads: Vec<ReviewThread>,
    pub commits: Vec<Commit>,
    /// Reactions on the pull request itself.
    pub reactions: Option<Vec<Reaction>>,
}

impl Activity {
    /// `pullRequestConversationThreads`.
    pub fn threads(&self) -> Vec<ReviewThread> {
        self.review_threads
            .iter()
            .chain(&self.overview_threads)
            .cloned()
            .collect()
    }
}

/// `PullRequestChecks`, the fresher read the summary prefers over the detail's own checks.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChecksRead {
    pub state: String,
    pub checks: Vec<Check>,
    pub workflow_approvals_required: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LineCount {
    pub additions: u64,
    pub deletions: u64,
}

/// `PullRequestChangeBreakdown`: the change's lines by what the files are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Breakdown {
    pub code: LineCount,
    pub tests: LineCount,
    pub mocks: LineCount,
    pub generated: LineCount,
    pub docs: LineCount,
}

impl Breakdown {
    /// The rows a breakdown shows, in the web's order, leaving out kinds with no lines.
    pub fn rows(&self) -> Vec<(String, LineCount)> {
        [
            ("Code", self.code),
            ("Tests", self.tests),
            ("Docs", self.docs),
            ("Mocks", self.mocks),
            ("Generated", self.generated),
        ]
        .into_iter()
        .filter(|(_, count)| count.additions + count.deletions > 0)
        .map(|(kind, count)| (crate::i18n::t_ctx(kind, "kind of changed file"), count))
        .collect()
    }
}

impl Detail {
    pub fn parse(value: &Value) -> Option<Self> {
        let detail: Self = serde_json::from_value(value.clone()).ok()?;
        (detail.number > 0).then_some(detail)
    }

    /// `can(action)`: the host offers it and the viewer may use it.
    pub fn can(&self, action: &str) -> bool {
        self.capabilities.actions.iter().any(|a| a == action)
            && self.viewer_permissions.actions.iter().any(|a| a == action)
    }

    /// `allowedPullRequestMergeMethods`.
    pub fn allowed_merge_methods(&self) -> Vec<String> {
        self.capabilities
            .merge_methods
            .iter()
            .filter(|method| self.merge_capabilities.get(method.as_str()) == Some(&true))
            .cloned()
            .collect()
    }

    pub fn conflicting(&self) -> bool {
        self.state == "open" && self.mergeability == "conflicting"
    }

    /// `canDeletePullRequestBranch`.
    pub fn can_delete_branch(&self) -> bool {
        self.state != "open"
            && self.capabilities.delete_branch == Some(true)
            && self.can("delete-branch")
    }
}

/// `resolvePullRequestState`: the key into the state presentation, `draft` for open drafts.
pub fn state_key(state: &str, draft: bool) -> &'static str {
    match (state, draft) {
        ("open", true) => "draft",
        ("open", false) => "open",
        ("merged", _) => "merged",
        _ => "closed",
    }
}

pub fn state_label(key: &str) -> String {
    let label = match key {
        "draft" => "Draft",
        "open" => "Open",
        "merged" => "Merged",
        _ => "Closed",
    };
    t_ctx(label, "pull request state")
}

/// `pullRequestChecksState`.
pub fn checks_state(checks: &[Check]) -> Option<&'static str> {
    if checks.is_empty() {
        return None;
    }
    let has = |status: &str| checks.iter().any(|c| c.status == status);
    if has("failure") || has("cancelled") {
        Some("failing")
    } else if has("pending") || has("action-required") {
        Some("pending")
    } else if has("success") {
        Some("passing")
    } else {
        None
    }
}

pub fn checks_state_label(state: &str) -> String {
    match state {
        "passing" => t("All checks have passed"),
        "failing" => t("Some checks were not successful"),
        _ => t("Some checks haven't completed yet"),
    }
}

fn is_workflow_approval(check: &Check) -> bool {
    check.status == "action-required"
        && check.url.as_deref().is_some_and(|url| {
            url.split("/actions/runs/")
                .nth(1)
                .is_some_and(|rest| rest.chars().next().is_some_and(|c| c.is_ascii_digit()))
        })
}

/// `pullRequestCheckStatusLabel`.
pub fn check_status_label(check: &Check) -> String {
    if is_workflow_approval(check) {
        return t("Awaiting approval");
    }
    let status = match check.status.as_str() {
        "pending" => "Running",
        "action-required" => return t("Awaiting action"),
        "success" => "Passed",
        "failure" => "Failed",
        "cancelled" => "Cancelled",
        "skipped" => "Skipped",
        _ => "Neutral",
    };
    t_ctx(status, "check status")
}

/// `summarizePullRequestChecks`.
pub fn summarize_checks(checks: &[Check]) -> String {
    let n = |v: usize| crate::i18n::number(v);
    if checks.is_empty() {
        return t("No checks reported");
    }
    let total = checks.len();
    let count = |statuses: &[&str]| {
        checks
            .iter()
            .filter(|c| statuses.contains(&c.status.as_str()))
            .count()
    };
    let workflows = checks.iter().filter(|c| is_workflow_approval(c)).count();
    let other_action = count(&["action-required"]) - workflows;
    let failed = count(&["failure", "cancelled"]);
    let pending = count(&["pending"]);
    let passed = count(&["success"]);
    if failed > 0 {
        return t_with("{failed} of {total} failing", &[("failed", &n(failed)), ("total", &n(total))]);
    }
    if workflows > 0 && other_action > 0 {
        return t_with(
            "{workflows, plural, one {{workflows} workflow} other {{workflows} workflows}} and {checks, plural, one {{checks} check} other {{checks} checks}} awaiting action",
            &[("workflows", &n(workflows)), ("checks", &n(other_action))],
        );
    }
    if workflows > 0 {
        return t_with(
            "{count, plural, one {{count} workflow awaiting approval} other {{count} workflows awaiting approval}}",
            &[("count", &n(workflows))],
        );
    }
    if other_action > 0 {
        return t_with(
            "{count, plural, one {{count} check awaiting action} other {{count} checks awaiting action}}",
            &[("count", &n(other_action))],
        );
    }
    if pending > 0 {
        return t_with("{pending} of {total} running", &[("pending", &n(pending)), ("total", &n(total))]);
    }
    if passed == total {
        t("All checks passed")
    } else {
        t_with("{passed} of {total} passing", &[("passed", &n(passed)), ("total", &n(total))])
    }
}

/// `pullRequestChecksCountLabel`: the short label beside a count trigger; none when all passed.
pub fn checks_count_label(checks: &[Check]) -> Option<String> {
    let count = |statuses: &[&str]| {
        checks
            .iter()
            .filter(|c| statuses.contains(&c.status.as_str()))
            .count()
    };
    let n = |v: usize| crate::i18n::number(v);
    let failed = count(&["failure", "cancelled"]);
    if failed > 0 {
        return Some(t_with(
            "{count, plural, one {{count} failed} other {{count} failed}}",
            &[("count", &n(failed))],
        ));
    }
    let action = count(&["action-required"]);
    if action > 0 {
        return Some(t_with(
            "{count, plural, one {{count} awaiting action} other {{count} awaiting action}}",
            &[("count", &n(action))],
        ));
    }
    let running = count(&["pending"]);
    (running > 0).then(|| {
        t_with("{count, plural, one {{count} running} other {{count} running}}", &[("count", &n(running))])
    })
}

/// `groupPullRequestChecks`: what needs attention, what runs, and what finished.
pub fn group_checks(checks: &[Check]) -> (Vec<&Check>, Vec<&Check>, Vec<&Check>) {
    let pick = |statuses: &[&str]| -> Vec<&Check> {
        checks
            .iter()
            .filter(|c| statuses.contains(&c.status.as_str()))
            .collect()
    };
    (
        pick(&["failure", "cancelled", "action-required"]),
        pick(&["pending"]),
        pick(&["success", "skipped", "neutral"]),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Approved,
    ChangesRequested,
    Dismissed,
}

impl Outcome {
    pub fn label(self) -> String {
        match self {
            Outcome::Approved => t_ctx("Approved", "review outcome"),
            Outcome::ChangesRequested => t("Changes requested"),
            Outcome::Dismissed => t("Review dismissed"),
        }
    }

    pub fn stale_label(self) -> String {
        match self {
            Outcome::Approved => t_ctx(
                "Approved earlier changes",
                "tooltip: this approval was given before the latest commits were pushed",
            ),
            Outcome::ChangesRequested => t_ctx(
                "Changes requested earlier changes",
                "tooltip: the reviewer requested changes on an older version, before the latest commits",
            ),
            Outcome::Dismissed => t_ctx(
                "Review dismissed earlier changes",
                "tooltip: a review of an older version, before the latest commits, was dismissed",
            ),
        }
    }
}

/// `pullRequestReviewOutcome`.
pub fn review_outcome(state: Option<&str>) -> Option<Outcome> {
    match state?.trim().to_lowercase().replace('_', "-").as_str() {
        "approved" => Some(Outcome::Approved),
        "changes-requested" => Some(Outcome::ChangesRequested),
        "dismissed" => Some(Outcome::Dismissed),
        _ => None,
    }
}

fn instant(iso: &str) -> i64 {
    super::timestamp_ms(Some(iso)).unwrap_or(i64::MIN)
}

/// `newestPullRequestCommitAt`.
pub fn newest_commit_at(commits: &[Commit]) -> Option<i64> {
    commits
        .iter()
        .filter_map(|c| super::timestamp_ms(Some(&c.committed_date)))
        .max()
}

/// `isPullRequestVerdictStale`.
pub fn verdict_stale(at: &str, newest_commit: Option<i64>) -> bool {
    match (newest_commit, super::timestamp_ms(Some(at))) {
        (Some(commit), Some(verdict)) => verdict < commit,
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutcomeEntry {
    pub key: String,
    pub actor: Option<Actor>,
    pub outcome: Outcome,
    pub at: String,
    pub stale: bool,
}

/// `latestPullRequestReviewOutcomes`: each reviewer's latest verdict, dismissals left out.
pub fn latest_review_outcomes(comments: &[Comment], commits: &[Commit]) -> Vec<OutcomeEntry> {
    let newest = newest_commit_at(commits);
    let mut order: Vec<String> = Vec::new();
    let mut latest: HashMap<String, OutcomeEntry> = HashMap::new();
    for comment in comments {
        let Some(outcome) = review_outcome(comment.review_state.as_deref()) else {
            continue;
        };
        let login = comment
            .author
            .as_ref()
            .map_or_else(|| format!("ghost:{}", comment.id), |a| a.login.clone());
        if let Some(current) = latest.get(&login)
            && instant(&current.at) > instant(&comment.created_at)
        {
            continue;
        }
        if !latest.contains_key(&login) {
            order.push(login.clone());
        }
        latest.insert(
            login.clone(),
            OutcomeEntry {
                key: login,
                actor: comment.author.clone(),
                outcome,
                at: comment.created_at.clone(),
                stale: verdict_stale(&comment.created_at, newest),
            },
        );
    }
    order
        .into_iter()
        .filter_map(|login| latest.remove(&login))
        .filter(|entry| entry.outcome != Outcome::Dismissed)
        .collect()
}

/// One reviewer avatar of the Reviewers row: requested reviewers first, then anyone who left a
/// verdict without being asked.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewerEntry {
    pub key: String,
    pub actor: Option<Actor>,
    pub outcome: Option<Outcome>,
    pub stale: bool,
}

pub fn reviewer_entries(detail: &Detail, activity: &Activity) -> Vec<ReviewerEntry> {
    let outcomes = latest_review_outcomes(&activity.comments, &activity.commits);
    let by_login = |login: &str| {
        outcomes.iter().find(|entry| {
            entry
                .actor
                .as_ref()
                .is_some_and(|a| a.login.eq_ignore_ascii_case(login))
        })
    };
    let reviewers = activity.reviewers.as_ref().unwrap_or(&detail.reviewers);
    let mut entries: Vec<ReviewerEntry> = reviewers
        .iter()
        .map(|actor| {
            let found = by_login(&actor.login);
            ReviewerEntry {
                key: actor.login.clone(),
                actor: Some(actor.clone()),
                outcome: found.map(|e| e.outcome),
                stale: found.is_some_and(|e| e.stale),
            }
        })
        .collect();
    for entry in &outcomes {
        let requested = reviewers.iter().any(|actor| {
            entry
                .actor
                .as_ref()
                .is_some_and(|a| a.login.eq_ignore_ascii_case(&actor.login))
        });
        if !requested {
            entries.push(ReviewerEntry {
                key: entry.key.clone(),
                actor: entry.actor.clone(),
                outcome: Some(entry.outcome),
                stale: entry.stale,
            });
        }
    }
    entries
}

/// `visibleBody`: a body that is only HTML comments has nothing to show.
pub fn visible_body(body: &str) -> Option<String> {
    let mut rest = body;
    let mut text = String::new();
    while let Some(start) = rest.find("<!--") {
        text.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => {
                rest = "";
                break;
            }
        }
    }
    text.push_str(rest);
    (!text.trim().is_empty()).then(|| body.trim().to_owned())
}

/// `PullRequestConversationItem`: a loose comment, or a review thread with its replies.
// Built per render and dropped; boxing the thread would only add an allocation each.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Comment(Comment),
    Thread {
        thread: ReviewThread,
        root: Comment,
        replies: Vec<Comment>,
        more_replies: u64,
        url: Option<String>,
    },
}

impl Item {
    pub fn id(&self) -> &str {
        match self {
            Item::Comment(comment) => &comment.id,
            Item::Thread { thread, .. } => &thread.id,
        }
    }

    pub fn created_at(&self) -> &str {
        match self {
            Item::Comment(comment) => &comment.created_at,
            Item::Thread { root, .. } => &root.created_at,
        }
    }

    pub fn comments(&self) -> Vec<&Comment> {
        match self {
            Item::Comment(comment) => vec![comment],
            Item::Thread { root, replies, .. } => {
                std::iter::once(root).chain(replies.iter()).collect()
            }
        }
    }

    pub fn thread(&self) -> Option<&ReviewThread> {
        match self {
            Item::Thread { thread, .. } => Some(thread),
            Item::Comment(_) => None,
        }
    }

    pub fn root(&self) -> &Comment {
        match self {
            Item::Comment(comment) => comment,
            Item::Thread { root, .. } => root,
        }
    }
}

/// `pullRequestConversationItems`: threads take their comments out of the flat list and sit at
/// their first comment's time between the loose comments.
pub fn conversation_items(comments: &[Comment], threads: &[ReviewThread]) -> Vec<Item> {
    let by_id: HashMap<&str, &Comment> = comments.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut claimed = std::collections::HashSet::new();
    let mut items: Vec<Item> = Vec::new();
    let mut thread_items: Vec<Item> = Vec::new();
    for thread in threads {
        let mut ordered: Vec<Comment> = thread
            .comments
            .iter()
            .map(|comment| {
                by_id.get(comment.id.as_str()).map_or_else(
                    || Comment {
                        id: comment.id.clone(),
                        kind: "review-comment".into(),
                        author: comment.author.clone(),
                        body: comment.body.clone(),
                        created_at: comment.created_at.clone(),
                        url: comment.url.clone(),
                        path: thread.path.clone(),
                        review_state: None,
                        reactions: comment.reactions.clone(),
                        can_edit: comment.can_edit,
                    },
                    |c| (*c).clone(),
                )
            })
            .collect();
        ordered.sort_by_key(|c| instant(&c.created_at));
        if ordered.is_empty() {
            continue;
        }
        for comment in &ordered {
            claimed.insert(comment.id.clone());
        }
        let more = thread
            .comment_count
            .unwrap_or(ordered.len() as u64)
            .saturating_sub(ordered.len() as u64);
        let url = ordered.iter().find_map(|c| c.url.clone());
        let root = ordered.remove(0);
        thread_items.push(Item::Thread {
            thread: thread.clone(),
            root,
            replies: ordered,
            more_replies: more,
            url,
        });
    }
    thread_items.sort_by_key(|item| instant(item.created_at()));
    let mut next = thread_items.into_iter().peekable();
    for comment in comments {
        if claimed.contains(&comment.id) {
            continue;
        }
        while next
            .peek()
            .is_some_and(|t| instant(t.created_at()) < instant(&comment.created_at))
        {
            items.push(next.next().unwrap());
        }
        items.push(Item::Comment(comment.clone()));
    }
    items.extend(next);
    items
}

/// `isPullRequestCommentFinished`: resolved threads and dismissed reviews fold away.
pub fn is_finished(comment: &Comment, thread: Option<&ReviewThread>) -> bool {
    thread.is_some_and(|t| t.is_resolved)
        || review_outcome(comment.review_state.as_deref()) == Some(Outcome::Dismissed)
}

/// `filterPullRequestConversationItems`.
pub fn filter_items(items: &[Item], bots: bool, resolved: bool) -> Vec<Item> {
    items
        .iter()
        .filter(|item| {
            item.comments().iter().any(|comment| {
                let verdict = matches!(
                    review_outcome(comment.review_state.as_deref()),
                    Some(Outcome::Approved | Outcome::ChangesRequested)
                );
                let bot = comment.author.as_ref().and_then(|a| a.is_bot) == Some(true);
                (bots || !bot || verdict) && (resolved || !is_finished(comment, item.thread()))
            })
        })
        .cloned()
        .collect()
}

/// `PullRequestTimelineEvent`.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: String,
    pub at: String,
    pub kind: EventKind,
    pub body: Option<String>,
    pub url: Option<String>,
    pub actor: Option<Actor>,
    pub commit_authors: Vec<Actor>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub path: Option<String>,
    pub review_state: Option<String>,
    pub thread: Option<TimelineThread>,
    /// The comment the event shows, for its reactions and editing.
    pub comment: Option<Comment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Opened,
    Commit,
    Comment,
    Review,
    Merged,
    Closed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineThread {
    pub id: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub replies: Vec<Event>,
    pub more_replies: u64,
    pub url: Option<String>,
    pub can_resolve: Option<bool>,
    pub has_cursor: bool,
}

fn comment_event(comment: &Comment) -> Event {
    Event {
        id: comment.id.clone(),
        at: comment.created_at.clone(),
        kind: if comment.kind == "review" {
            EventKind::Review
        } else {
            EventKind::Comment
        },
        body: visible_body(&comment.body),
        url: comment.url.clone(),
        actor: comment.author.clone(),
        commit_authors: Vec::new(),
        additions: None,
        deletions: None,
        path: comment.path.clone(),
        review_state: comment.review_state.clone(),
        thread: None,
        comment: Some(comment.clone()),
    }
}

fn plain_event(id: &str, at: &str, kind: EventKind, actor: Option<Actor>) -> Event {
    Event {
        id: id.into(),
        at: at.into(),
        kind,
        body: None,
        url: None,
        actor,
        commit_authors: Vec::new(),
        additions: None,
        deletions: None,
        path: None,
        review_state: None,
        thread: None,
        comment: None,
    }
}

/// `buildPullRequestTimeline`: newest first.
pub fn timeline(detail: &Detail, activity: &Activity) -> Vec<Event> {
    let author = activity.author.clone().or_else(|| detail.author.clone());
    let mut events = vec![plain_event("created", &detail.created_at, EventKind::Opened, author)];
    events.extend(activity.commits.iter().map(|commit| Event {
        body: (!commit.message_headline.is_empty()).then(|| commit.message_headline.clone()),
        actor: commit.authors.first().cloned(),
        commit_authors: commit.authors.clone(),
        additions: commit.additions,
        deletions: commit.deletions,
        ..plain_event(&commit.oid, &commit.committed_date, EventKind::Commit, None)
    }));
    for item in conversation_items(&activity.comments, &activity.threads()) {
        match item {
            Item::Comment(comment) => events.push(comment_event(&comment)),
            Item::Thread {
                thread,
                root,
                replies,
                more_replies,
                url,
            } => events.push(Event {
                thread: Some(TimelineThread {
                    id: thread.id.clone(),
                    path: thread.path.clone(),
                    line: thread.line,
                    is_resolved: thread.is_resolved,
                    is_outdated: thread.is_outdated,
                    replies: replies.iter().map(comment_event).collect(),
                    more_replies,
                    url,
                    can_resolve: thread.can_resolve,
                    has_cursor: thread.next_comments_cursor.is_some(),
                }),
                ..comment_event(&root)
            }),
        }
    }
    if let Some(merged) = &detail.merged_at {
        events.push(plain_event("merged", merged, EventKind::Merged, None));
    } else if let Some(closed) = &detail.closed_at {
        events.push(plain_event("closed", closed, EventKind::Closed, None));
    }
    events.sort_by_key(|event| std::cmp::Reverse(instant(&event.at)));
    events
}

/// `PullRequestTimelineRow`: loose comments in a row fold into one conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Event(Box<Event>),
    Comments(Vec<Event>),
}

/// `groupPullRequestTimelineConversations`.
pub fn group_timeline(events: Vec<Event>) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for event in events {
        let loose = matches!(event.kind, EventKind::Comment | EventKind::Review)
            && event.thread.is_none()
            && review_outcome(event.review_state.as_deref()).is_none();
        if loose {
            if let Some(Row::Comments(events)) = rows.last_mut() {
                events.push(event);
                continue;
            }
            rows.push(Row::Comments(vec![event]));
        } else {
            rows.push(Row::Event(Box::new(event)));
        }
    }
    rows
}

/// `resolvePullRequestPrimaryControl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Resolve,
    Ready,
    Merge,
    EnableAutoMerge,
    AutoMergeArmed,
    Merged,
    Closed,
}

/// A native stack that owns merging (`stackOwnsMerge`) takes merging this layer alone away.
pub fn primary_control(detail: &Detail, checks_state: Option<&str>, stack_owns_merge: bool) -> Option<Primary> {
    match detail.state.as_str() {
        "merged" => return Some(Primary::Merged),
        "closed" => return Some(Primary::Closed),
        _ => {}
    }
    if detail.mergeability == "conflicting" {
        return Some(Primary::Resolve);
    }
    if detail.is_draft {
        return detail.can("ready").then_some(Primary::Ready);
    }
    if detail.auto_merge_enabled == Some(true) {
        return Some(Primary::AutoMergeArmed);
    }
    if detail.allowed_merge_methods().is_empty() {
        return None;
    }
    if detail.auto_merge_enabled == Some(false)
        && checks_state.is_some_and(|s| s != "passing")
        && !stack_owns_merge
        && detail.can("enable-auto-merge")
    {
        return Some(Primary::EnableAutoMerge);
    }
    (!stack_owns_merge && detail.can("merge")).then_some(Primary::Merge)
}

/// `resolvePullRequestMergeMethod`: the last pick, the project's default, the server's
/// default, then the host's first.
pub fn resolve_merge_method(allowed: &[String], picks: &[Option<&str>]) -> String {
    for method in picks.iter().flatten() {
        if allowed.iter().any(|m| m == method) {
            return (*method).to_owned();
        }
    }
    allowed.first().cloned().unwrap_or_else(|| "merge".into())
}

/// `PULL_REQUEST_MERGE_METHOD_LABELS`.
pub fn merge_method_label(method: &str) -> String {
    match method {
        "squash" => t("Squash and merge"),
        "rebase" => t("Rebase and merge"),
        "fast-forward" => t("Fast-forward merge"),
        _ => t("Merge"),
    }
}

/// `AUTO_MERGE_LABELS`.
pub fn auto_merge_label(method: &str) -> String {
    match method {
        "squash" => t("Auto-merge (squash and merge)"),
        "rebase" => t("Auto-merge (rebase and merge)"),
        "fast-forward" => t("Auto-merge (fast-forward merge)"),
        _ => t("Auto-merge (merge)"),
    }
}

/// `actionFailureLabels`.
pub fn action_failure_label(action: &str, term: Term) -> String {
    let term = [("term", term.kind())];
    match action {
        "merge" => t_with(
            "Could not merge this {term, select, mr {merge request} cr {change request} other {pull request}}",
            &term,
        ),
        "ready" => t("Could not mark this ready for review"),
        "draft" => t("Could not convert this to a draft"),
        "close" => t_with(
            "Could not close this {term, select, mr {merge request} cr {change request} other {pull request}}",
            &term,
        ),
        "reopen" => t_with(
            "Could not reopen this {term, select, mr {merge request} cr {change request} other {pull request}}",
            &term,
        ),
        "update-branch" => t("Could not update this branch"),
        "enable-auto-merge" => t("Could not turn on auto-merge"),
        "disable-auto-merge" => t("Could not turn off auto-merge"),
        "revert" => t_with(
            "Could not open a revert {term, select, mr {merge request} cr {change request} other {pull request}}",
            &term,
        ),
        "delete-branch" => t("Could not delete this branch"),
        _ => t("Could not approve workflows"),
    }
}

/// The host's words for its change requests (`ChangeRequestTerminology`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Term {
    pub short: &'static str,
    pub singular: &'static str,
    pub title: &'static str,
}

impl Term {
    /// `changeRequestTermKind`: picks the noun in a translated `{term, select, …}` sentence.
    pub fn kind(self) -> &'static str {
        match self.singular {
            "merge request" => "mr",
            "change request" => "cr",
            _ => "pr",
        }
    }
}

pub fn term(provider: &str) -> Term {
    if provider == "gitlab" {
        Term {
            short: "MR",
            singular: "merge request",
            title: "Merge request",
        }
    } else {
        Term {
            short: "PR",
            singular: "pull request",
            title: "Pull request",
        }
    }
}

/// `openOnHostLabel`.
pub fn open_on_host_label(provider: &str) -> String {
    let name = super::pull_requests::provider_name(provider);
    if name.is_empty() || name == provider {
        t("Open on host")
    } else {
        t_with("Open on {host}", &[("host", name)])
    }
}

/// `checkoutCommand`: how the host's CLI checks the change out.
pub fn checkout_command(provider: &str, number: u64) -> Option<String> {
    match provider {
        "github" => Some(format!("gh pr checkout {number}")),
        "gitlab" => Some(format!("glab mr checkout {number}")),
        _ => None,
    }
}

/// A change request link as the host's definition parses it.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub provider: &'static str,
    pub host: String,
    pub repository: String,
    pub number: u64,
    pub repository_url: String,
}

/// `parseChangeRequestUrl` for GitHub's `/<owner>/<repo>/pull/<n>` and GitLab's
/// `/<group>/<repo>/-/merge_requests/<n>`.
pub fn parse_change_request_url(raw: &str) -> Option<Link> {
    let url = url::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_lowercase();
    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    let segments: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    let origin = format!("{}://{authority}", url.scheme());
    if let Some(index) = segments.iter().position(|s| *s == "-")
        && segments.get(index + 1) == Some(&"merge_requests")
        && index >= 2
    {
        let number = segments.get(index + 2)?.parse().ok().filter(|n| *n > 0)?;
        let repository = segments[..index].join("/");
        return Some(Link {
            provider: "gitlab",
            repository_url: format!("{origin}/{repository}"),
            host: authority,
            repository,
            number,
        });
    }
    if segments.len() >= 4 && segments[2] == "pull" {
        let number = segments[3].parse().ok().filter(|n| *n > 0)?;
        let repository = format!("{}/{}", segments[0], segments[1]);
        return Some(Link {
            provider: "github",
            repository_url: format!("{origin}/{repository}"),
            host: authority,
            repository,
            number,
        });
    }
    None
}

/// `authorProfileUrl`: GitHub and GitLab profiles sit at the host's root; bots have none.
pub fn author_profile_url(provider: &str, actor: &Actor, repository_url: &str) -> Option<String> {
    if actor.is_bot == Some(true) || actor.login.ends_with("[bot]") {
        return None;
    }
    let base = url::Url::parse(repository_url).ok()?;
    match provider {
        "github" | "gitlab" => base.join(&format!("/{}", actor.login)).ok().map(String::from),
        _ => None,
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// What a thread's Pull request tab opens (`threadPullRequestPanelTarget`): the thread's current
/// linked pull request, else the legacy link, else its branch's.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub reference: Reference,
    pub url: Option<String>,
}

fn target_of(value: &Value, project_id: &str) -> Option<Target> {
    let number = value.get("number").and_then(Value::as_u64).filter(|n| *n > 0)?;
    Some(Target {
        reference: Reference {
            project_id: text(value, "projectId").unwrap_or(project_id).to_owned(),
            host: text(value, "host").map(str::to_lowercase),
            repository: text(value, "repository")?.to_owned(),
            number,
        },
        url: text(value, "url").map(str::to_owned),
    })
}

/// `resolveThreadCurrentPullRequestLink`: the one open link, else the newest open one, else the
/// most recently updated.
pub fn current_link(links: &[Value]) -> Option<&Value> {
    let visible: Vec<&Value> = links
        .iter()
        .filter(|link| text(link, "source") != Some("stack-dismissed"))
        .collect();
    let state = |link: &Value| {
        link.pointer("/snapshot/state")
            .and_then(Value::as_str)
            .unwrap_or("open")
            .to_owned()
    };
    let at = |link: &Value, key: &str| {
        super::timestamp_ms(
            link.pointer(&format!("/snapshot/{key}"))
                .and_then(Value::as_str)
                .or_else(|| text(link, "linkedAt")),
        )
        .unwrap_or(0)
    };
    let open: Vec<&Value> = visible.iter().copied().filter(|l| state(l) == "open").collect();
    if let [only] = open.as_slice() {
        return Some(only);
    }
    if !open.is_empty() {
        return open.into_iter().max_by_key(|l| at(l, "linkedAt"));
    }
    visible.into_iter().max_by_key(|l| at(l, "updatedAt").max(at(l, "syncedAt")))
}

pub fn thread_target(thread: &ThreadShell) -> Option<Target> {
    let present = |value: &Option<Value>| value.as_ref().filter(|v| !v.is_null()).cloned();
    let legacy = present(&thread.linked_pull_request);
    let links = thread.pull_requests.as_deref().unwrap_or(&[]);
    if let Some(current) = current_link(links) {
        let current = target_of(current, &thread.project_id)?;
        if let Some(legacy) = legacy.as_ref().and_then(|l| target_of(l, &thread.project_id))
            && legacy.reference.number == current.reference.number
            && legacy
                .reference
                .repository
                .eq_ignore_ascii_case(&current.reference.repository)
        {
            return Some(Target {
                reference: Reference {
                    host: current.reference.host.clone(),
                    ..legacy.reference
                },
                url: legacy.url.or(current.url),
            });
        }
        return Some(current);
    }
    legacy
        .or_else(|| present(&thread.branch_pull_request))
        .and_then(|value| target_of(&value, &thread.project_id))
}

/// `pullRequestPanelContext`: a pull request the thread links is shown as the thread's, with
/// handoffs into this thread; any other is a page's.
pub fn in_thread(thread: &ThreadShell, reference: &Reference) -> bool {
    if thread.project_id != reference.project_id {
        return false;
    }
    let links = thread.pull_requests.as_deref().unwrap_or(&[]);
    let same = |value: &Value| {
        value.get("number").and_then(Value::as_u64) == Some(reference.number)
            && text(value, "repository")
                .is_some_and(|r| r.eq_ignore_ascii_case(&reference.repository))
    };
    if !links.is_empty() {
        return links.iter().any(same);
    }
    [&thread.linked_pull_request, &thread.branch_pull_request]
        .into_iter()
        .flatten()
        .any(same)
}

/// The state glyph of a thread's link before its detail is read: its synced snapshot.
pub fn snapshot_state(links: &[Value], reference: &Reference) -> Option<(String, bool)> {
    links.iter().find_map(|link| {
        let same = link.get("number").and_then(Value::as_u64) == Some(reference.number)
            && text(link, "repository")
                .is_some_and(|r| r.eq_ignore_ascii_case(&reference.repository));
        let snapshot = link.get("snapshot").filter(|s| !s.is_null())?;
        same.then(|| {
            (
                text(snapshot, "state").unwrap_or("open").to_owned(),
                snapshot.get("isDraft").and_then(Value::as_bool) == Some(true),
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(id: &str, at: &str, review: Option<&str>, login: &str) -> Comment {
        Comment {
            id: id.into(),
            kind: if review.is_some() { "review" } else { "issue-comment" }.into(),
            author: Some(Actor {
                login: login.into(),
                ..Actor::default()
            }),
            body: format!("body {id}"),
            created_at: at.into(),
            url: None,
            path: None,
            review_state: review.map(str::to_owned),
            reactions: Vec::new(),
            can_edit: None,
        }
    }

    fn check(status: &str) -> Check {
        Check {
            name: status.into(),
            status: status.into(),
            description: None,
            url: None,
            required: None,
            placeholder: None,
        }
    }

    #[test]
    fn checks_roll_up_and_summarize_as_the_web_does() {
        assert_eq!(checks_state(&[]), None);
        assert_eq!(checks_state(&[check("success"), check("pending")]), Some("pending"));
        assert_eq!(checks_state(&[check("success"), check("cancelled")]), Some("failing"));
        assert_eq!(checks_state(&[check("success"), check("skipped")]), Some("passing"));
        assert_eq!(summarize_checks(&[check("success"), check("failure")]), "1 of 2 failing");
        assert_eq!(summarize_checks(&[check("success"), check("pending")]), "1 of 2 running");
        assert_eq!(summarize_checks(&[check("success")]), "All checks passed");
        assert_eq!(summarize_checks(&[check("success"), check("skipped")]), "1 of 2 passing");
        let mut approval = check("action-required");
        approval.url = Some("https://github.com/o/r/actions/runs/42".into());
        assert_eq!(summarize_checks(&[approval.clone()]), "1 workflow awaiting approval");
        assert_eq!(check_status_label(&approval), "Awaiting approval");
        assert_eq!(checks_count_label(&[check("success")]), None);
        assert_eq!(checks_count_label(&[check("failure"), check("failure")]).as_deref(), Some("2 failed"));
    }

    #[test]
    fn latest_verdict_per_reviewer_wins_and_goes_stale_after_a_push() {
        let comments = vec![
            comment("1", "2026-11-01T00:00:00Z", Some("CHANGES_REQUESTED"), "ada"),
            comment("2", "2026-11-03T00:00:00Z", Some("APPROVED"), "ada"),
            comment("3", "2026-11-02T00:00:00Z", Some("APPROVED"), "bob"),
            comment("4", "2026-11-02T00:00:00Z", Some("DISMISSED"), "eve"),
        ];
        let commits = vec![Commit {
            oid: "abc".into(),
            message_headline: "x".into(),
            committed_date: "2026-11-02T12:00:00Z".into(),
            additions: None,
            deletions: None,
            changed_files: None,
            authors: Vec::new(),
        }];
        let outcomes = latest_review_outcomes(&comments, &commits);
        assert_eq!(outcomes.len(), 2);
        assert_eq!(outcomes[0].key, "ada");
        assert_eq!(outcomes[0].outcome, Outcome::Approved);
        assert!(!outcomes[0].stale);
        assert_eq!(outcomes[1].key, "bob");
        assert!(outcomes[1].stale);
    }

    #[test]
    fn threads_claim_their_comments_and_sit_at_their_first_comment() {
        let comments = vec![
            comment("a", "2026-11-01T00:00:00Z", None, "ada"),
            comment("t1", "2026-11-02T00:00:00Z", None, "bob"),
            comment("c", "2026-11-03T00:00:00Z", None, "ada"),
        ];
        let thread = ReviewThread {
            id: "thread".into(),
            path: Some("src/a.rs".into()),
            line: Some(3),
            side: None,
            is_resolved: true,
            is_outdated: false,
            comments: vec![
                ThreadComment {
                    id: "t2".into(),
                    author: None,
                    body: "reply".into(),
                    created_at: "2026-11-02T01:00:00Z".into(),
                    url: None,
                    reactions: Vec::new(),
                    can_edit: None,
                    review_url: None,
                },
                ThreadComment {
                    id: "t1".into(),
                    author: None,
                    body: "root".into(),
                    created_at: "2026-11-02T00:00:00Z".into(),
                    url: None,
                    reactions: Vec::new(),
                    can_edit: None,
                    review_url: None,
                },
            ],
            comment_count: Some(3),
            next_comments_cursor: None,
            can_resolve: None,
        };
        let items = conversation_items(&comments, &[thread]);
        let ids: Vec<&str> = items.iter().map(Item::id).collect();
        assert_eq!(ids, ["a", "thread", "c"]);
        let Item::Thread { root, replies, more_replies, .. } = &items[1] else {
            panic!("thread")
        };
        assert_eq!(root.id, "t1");
        assert_eq!(replies[0].id, "t2");
        assert_eq!(replies[0].kind, "review-comment");
        assert_eq!(*more_replies, 1);
        assert_eq!(filter_items(&items, false, false).len(), 2);
        assert_eq!(filter_items(&items, false, true).len(), 3);
    }

    #[test]
    fn timeline_is_newest_first_and_folds_loose_comments() {
        let detail = Detail {
            number: 7,
            created_at: "2026-11-01T00:00:00Z".into(),
            merged_at: Some("2026-11-05T00:00:00Z".into()),
            closed_at: Some("2026-11-05T00:00:00Z".into()),
            ..Detail::default()
        };
        let activity = Activity {
            comments: vec![
                comment("1", "2026-11-02T00:00:00Z", None, "ada"),
                comment("2", "2026-11-03T00:00:00Z", None, "bob"),
                comment("3", "2026-11-04T00:00:00Z", Some("APPROVED"), "bob"),
            ],
            ..Activity::default()
        };
        let events = timeline(&detail, &activity);
        let kinds: Vec<EventKind> = events.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            [EventKind::Merged, EventKind::Review, EventKind::Comment, EventKind::Comment, EventKind::Opened]
        );
        let rows = group_timeline(events);
        assert_eq!(rows.len(), 4);
        assert!(matches!(&rows[2], Row::Comments(events) if events.len() == 2));
    }

    #[test]
    fn primary_control_follows_state_then_conflicts_then_drafts() {
        let mut detail = Detail {
            state: "open".into(),
            mergeability: "mergeable".into(),
            capabilities: Capabilities {
                actions: vec!["merge".into(), "ready".into(), "enable-auto-merge".into()],
                merge_methods: vec!["squash".into(), "merge".into()],
                ..Capabilities::default()
            },
            viewer_permissions: ViewerPermissions {
                actions: vec!["merge".into(), "ready".into(), "enable-auto-merge".into()],
                ..ViewerPermissions::default()
            },
            merge_capabilities: HashMap::from([("squash".into(), true), ("merge".into(), false)]),
            ..Detail::default()
        };
        assert_eq!(detail.allowed_merge_methods(), ["squash"]);
        assert_eq!(primary_control(&detail, Some("passing"), false), Some(Primary::Merge));
        assert_eq!(primary_control(&detail, Some("passing"), true), None, "the stack merges instead");
        detail.auto_merge_enabled = Some(false);
        assert_eq!(primary_control(&detail, Some("pending"), false), Some(Primary::EnableAutoMerge));
        detail.is_draft = true;
        assert_eq!(primary_control(&detail, None, false), Some(Primary::Ready));
        detail.mergeability = "conflicting".into();
        assert_eq!(primary_control(&detail, None, false), Some(Primary::Resolve));
        detail.state = "merged".into();
        assert_eq!(primary_control(&detail, None, false), Some(Primary::Merged));
        assert_eq!(
            resolve_merge_method(&["merge".into(), "squash".into()], &[None, Some("squash")]),
            "squash"
        );
    }

    #[test]
    fn parses_github_and_gitlab_links() {
        let link = parse_change_request_url("https://github.com/t3dotgg/t3code/pull/42/files").unwrap();
        assert_eq!(
            (link.provider, link.host.as_str(), link.repository.as_str(), link.number),
            ("github", "github.com", "t3dotgg/t3code", 42)
        );
        assert_eq!(link.repository_url, "https://github.com/t3dotgg/t3code");
        let link =
            parse_change_request_url("https://gitlab.example.com/a/b/c/-/merge_requests/9").unwrap();
        assert_eq!((link.provider, link.repository.as_str(), link.number), ("gitlab", "a/b/c", 9));
        assert!(parse_change_request_url("https://github.com/t3dotgg/t3code/issues/4").is_none());
        let actor = Actor {
            login: "ada".into(),
            ..Actor::default()
        };
        assert_eq!(
            author_profile_url("github", &actor, "https://github.com/t3dotgg/t3code").as_deref(),
            Some("https://github.com/ada")
        );
    }

    #[test]
    fn visible_body_drops_marker_only_bodies() {
        assert_eq!(visible_body("<!-- bot -->\n"), None);
        assert_eq!(visible_body(" hi <!-- x -->").as_deref(), Some("hi <!-- x -->"));
    }

    #[test]
    fn decodes_a_detail_with_activity_fields_absent() {
        let detail = Detail::parse(&json!({
            "provider": "github", "projectId": "p1", "repository": "o/r", "number": 4,
            "title": "T", "body": "", "url": "https://github.com/o/r/pull/4", "author": null,
            "state": "open", "isDraft": false, "mergeability": "unknown", "additions": 1,
            "deletions": 2, "changedFiles": 3, "headBranch": "h", "baseBranch": "main",
            "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-01T00:00:00Z",
            "mergedAt": null, "closedAt": null, "reviewers": [], "labels": [], "checks": [],
            "mergeCapabilities": {"merge": true, "squash": false, "rebase": false},
            "capabilities": {"diff": true, "comment": true, "actions": ["merge"], "mergeMethods": ["merge"],
                "search": true, "review": {"inlineComment": true, "reply": true, "resolve": true, "verdicts": []},
                "reviewers": {"request": false, "listCandidates": false}},
            "viewerPermissions": {"actions": ["merge"], "comment": true, "resolve": true, "verdicts": [], "requestReviewers": false}
        }))
        .unwrap();
        assert_eq!(detail.allowed_merge_methods(), ["merge"]);
        assert!(detail.can("merge"));
    }
}
