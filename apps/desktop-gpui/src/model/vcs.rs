//! Git, ref and workspace rules the branch picker, the workspace selector and the git actions
//! share: `BranchToolbar.logic.ts`, `GitActionsControl.logic.ts`,
//! `packages/client-runtime/src/state/{gitActions,vcsAction}.ts` and `@t3tools/shared/git`.

use crate::i18n::{number, t, t_ctx, t_with};
use serde_json::Value;

/// `VcsStatusResult`: a `subscribeVcsStatus` snapshot with its local and remote parts merged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VcsStatus {
    pub is_repo: bool,
    pub provider: Option<String>,
    pub has_primary_remote: bool,
    pub is_default_ref: bool,
    pub ref_name: Option<String>,
    pub has_changes: bool,
    pub working_tree: (u64, u64),
    /// `workingTree.rootPath`: the folder every changed file is relative to.
    pub root_path: Option<String>,
    /// `workingTree.files`: path, insertions, deletions.
    pub files: Vec<(String, u64, u64)>,
    /// `branchChanges`: base ref, insertions, deletions.
    pub branch_changes: Option<(Option<String>, u64, u64)>,
    pub has_upstream: bool,
    pub ahead: u64,
    pub behind: u64,
    pub ahead_of_default: Option<u64>,
    pub open_pr: bool,
}

impl VcsStatus {
    /// `applyGitStatusStreamEvent`: a remote update before any snapshot reads as an empty repo.
    pub fn parse(item: &Value) -> Self {
        let local = item.get("local").filter(|l| l.is_object());
        let remote = item.get("remote").filter(|r| r.is_object());
        let flag = |part: Option<&Value>, key: &str| {
            part.and_then(|p| p.get(key))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        let count =
            |part: Option<&Value>, pointer: &str| part.and_then(|p| p.pointer(pointer)).and_then(Value::as_u64);
        let files = local
            .and_then(|l| l.pointer("/workingTree/files"))
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|f| {
                        Some((
                            f.get("path")?.as_str()?.to_owned(),
                            f.get("insertions").and_then(Value::as_u64).unwrap_or(0),
                            f.get("deletions").and_then(Value::as_u64).unwrap_or(0),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            is_repo: local
                .and_then(|l| l.get("isRepo"))
                .and_then(Value::as_bool)
                .unwrap_or(true),
            provider: local
                .and_then(|l| l.pointer("/sourceControlProvider/kind"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            has_primary_remote: flag(local, "hasPrimaryRemote"),
            is_default_ref: flag(local, "isDefaultRef"),
            ref_name: local
                .and_then(|l| l.get("refName"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            has_changes: flag(local, "hasWorkingTreeChanges"),
            working_tree: (
                count(local, "/workingTree/insertions").unwrap_or(0),
                count(local, "/workingTree/deletions").unwrap_or(0),
            ),
            root_path: local
                .and_then(|l| l.pointer("/workingTree/rootPath"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            files,
            branch_changes: local
                .and_then(|l| l.get("branchChanges"))
                .filter(|b| b.is_object())
                .map(|b| {
                    (
                        b.get("baseRef").and_then(Value::as_str).map(str::to_owned),
                        b.get("insertions").and_then(Value::as_u64).unwrap_or(0),
                        b.get("deletions").and_then(Value::as_u64).unwrap_or(0),
                    )
                }),
            has_upstream: flag(remote, "hasUpstream"),
            ahead: count(remote, "/aheadCount").unwrap_or(0),
            behind: count(remote, "/behindCount").unwrap_or(0),
            ahead_of_default: count(remote, "/aheadOfDefaultCount"),
            open_pr: remote
                .and_then(|r| r.pointer("/pr/state"))
                .and_then(Value::as_str)
                == Some("open"),
        }
    }

    /// `changeRequestTermKind`: GitLab says MR, an unknown host "change request".
    pub fn term(&self) -> Term {
        match self.provider.as_deref() {
            Some("gitlab") => Term::Mr,
            Some(
                "github" | "bitbucket" | "azure-devops" | "forgejo" | "gitcafe" | "cursor-origin"
                | "tanstack-source",
            ) => Term::Pr,
            _ => Term::Cr,
        }
    }
}

/// What a host calls a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Term {
    Pr,
    Mr,
    Cr,
}

impl Term {
    /// `changeRequestTermKind`: the `term` a message's `select` picks by.
    fn kind(self) -> &'static str {
        match self {
            Term::Pr => "pr",
            Term::Mr => "mr",
            Term::Cr => "cr",
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Refs and the branch picker
// ---------------------------------------------------------------------------------------------

/// `VcsRef`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VcsRef {
    pub name: String,
    pub is_remote: bool,
    pub remote_name: Option<String>,
    pub current: bool,
    pub is_default: bool,
    pub worktree_path: Option<String>,
}

impl VcsRef {
    pub fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            name: value.get("name")?.as_str()?.to_owned(),
            is_remote: value.get("isRemote").and_then(Value::as_bool) == Some(true),
            remote_name: value
                .get("remoteName")
                .and_then(Value::as_str)
                .map(str::to_owned),
            current: value.get("current").and_then(Value::as_bool) == Some(true),
            is_default: value.get("isDefault").and_then(Value::as_bool) == Some(true),
            worktree_path: value
                .get("worktreePath")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }
}

/// One `vcs.listRefs` page (`VcsListRefsResult`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RefPage {
    pub refs: Vec<VcsRef>,
    pub next_cursor: Option<u64>,
    pub total_count: u64,
}

impl RefPage {
    pub fn parse(value: &Value) -> Self {
        Self {
            refs: value
                .get("refs")
                .and_then(Value::as_array)
                .map(|refs| refs.iter().filter_map(VcsRef::parse).collect())
                .unwrap_or_default(),
            next_cursor: value.get("nextCursor").and_then(Value::as_u64),
            total_count: value.get("totalCount").and_then(Value::as_u64).unwrap_or(0),
        }
    }

    /// `usePaginatedBranches`: later pages replace refs of the same name.
    pub fn extend(&mut self, next: RefPage) {
        for r in next.refs {
            match self.refs.iter().position(|existing| existing.name == r.name) {
                Some(index) => self.refs[index] = r,
                None => self.refs.push(r),
            }
        }
        self.next_cursor = next.next_cursor;
        self.total_count = self.total_count.max(next.total_count);
    }
}

/// `usePaginatedBranches`' page size.
pub const REF_PAGE_LIMIT: u64 = 100;

/// `sanitizeNewRefName`: refs cannot hold ASCII whitespace.
pub fn sanitize_new_ref_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_space = false;
    for c in raw.trim().chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b') {
            if !in_space {
                out.push('-');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// `deriveLocalBranchNameFromRemoteRef`.
pub fn local_name_from_remote(name: &str, remote: Option<&str>) -> String {
    if let Some(remote) = remote.filter(|r| !r.is_empty())
        && let Some(rest) = name.strip_prefix(&format!("{remote}/"))
    {
        return rest.to_owned();
    }
    match name.find('/') {
        Some(index) if index > 0 && index < name.len() - 1 => name[index + 1..].to_owned(),
        _ => name.to_owned(),
    }
}

/// `BranchPickerRefItem`'s badge.
pub fn ref_badge(r: &VcsRef, project_cwd: Option<&str>) -> Option<String> {
    let elsewhere = matches!((&r.worktree_path, project_cwd), (Some(path), Some(cwd)) if path != cwd);
    if r.current {
        Some(t_ctx("current", "git ref badge, the checked-out branch"))
    } else if elsewhere {
        Some(t_ctx("worktree", "git ref badge, checked out in another worktree"))
    } else if r.is_remote {
        Some(t_ctx("remote", "git ref badge, a remote branch"))
    } else if r.is_default {
        Some(t_ctx("default", "git ref badge, the default branch"))
    } else {
        None
    }
}

/// A row of the picker: a listed ref, or "Create new ref" for what was typed.
#[derive(Clone, Debug, PartialEq)]
pub enum PickerItem {
    Ref(String),
    Create(String),
}

/// `shouldIncludeBranchPickerItem` for a listed ref.
pub fn ref_matches(name: &str, normalized_query: &str) -> bool {
    if normalized_query.is_empty() {
        return true;
    }
    let lower = name.to_lowercase();
    if lower.contains(normalized_query) {
        return true;
    }
    let sanitized = sanitize_new_ref_name(normalized_query);
    !sanitized.is_empty() && sanitized != normalized_query && lower.contains(&sanitized)
}

/// The picker's rows: refs that match, then "Create new ref" unless a ref has that exact name.
pub fn picker_items(refs: &[VcsRef], query: &str, can_create: bool) -> Vec<PickerItem> {
    let trimmed = query.trim();
    let normalized = trimmed.to_lowercase();
    let mut items: Vec<PickerItem> = refs
        .iter()
        .filter(|r| ref_matches(&r.name, &normalized))
        .map(|r| PickerItem::Ref(r.name.clone()))
        .collect();
    let new_name = sanitize_new_ref_name(trimmed);
    if can_create && !trimmed.is_empty() && !refs.iter().any(|r| r.name == new_name) {
        items.push(PickerItem::Create(trimmed.to_owned()));
    }
    items
}

/// `workspaceRelativeFilePath` (POSIX): `path` relative to `root`, "." for the root itself.
pub fn relative_path(path: &str, root: &str) -> Option<String> {
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return None;
    }
    if path.trim_end_matches('/') == root {
        return Some(".".into());
    }
    let rest = path.strip_prefix(&format!("{root}/"))?.trim_start_matches('/');
    let mut depth = 0i32;
    for segment in rest.split('/') {
        if segment == ".." {
            depth -= 1;
        } else if !segment.is_empty() && segment != "." {
            depth += 1;
        }
        if depth < 0 {
            return None;
        }
    }
    Some(rest.to_owned())
}

/// `resolveBranchSelectionTarget`.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionTarget {
    pub checkout_cwd: String,
    pub next_worktree_path: Option<String>,
    pub reuse_existing_worktree: bool,
    pub stays_in_active_checkout: bool,
}

pub fn selection_target(
    project_cwd: &str,
    checkout_root: Option<&str>,
    active_worktree: Option<&str>,
    r: &VcsRef,
) -> SelectionTarget {
    if let Some(worktree) = &r.worktree_path {
        // Until the project's checkout root loads, a checkout containing the project counts as
        // its own.
        let is_project_checkout = match checkout_root {
            None => relative_path(project_cwd, worktree).is_some(),
            Some(root) => relative_path(root, worktree).as_deref() == Some("."),
        };
        let next = (!is_project_checkout).then(|| worktree.clone());
        return SelectionTarget {
            checkout_cwd: worktree.clone(),
            stays_in_active_checkout: next.as_deref() == active_worktree,
            next_worktree_path: next,
            reuse_existing_worktree: true,
        };
    }
    let next = match active_worktree {
        Some(_) if r.is_default => None,
        other => other.map(str::to_owned),
    };
    SelectionTarget {
        checkout_cwd: next.clone().unwrap_or_else(|| project_cwd.to_owned()),
        stays_in_active_checkout: next.as_deref() == active_worktree,
        next_worktree_path: next,
        reuse_existing_worktree: false,
    }
}

/// `resolveConfirmedSelectedRef`: a worktree claim stands only when a fresh read there finds the
/// ref checked out.
pub fn confirmed_ref(listed: &VcsRef, fresh: Option<&RefPage>) -> VcsRef {
    let checked_out = fresh.is_some_and(|page| {
        page.refs
            .iter()
            .any(|r| r.name == listed.name && !r.is_remote && r.current)
    });
    if checked_out {
        listed.clone()
    } else {
        VcsRef {
            worktree_path: None,
            ..listed.clone()
        }
    }
}

/// `EnvMode`: run in the current checkout or start a new worktree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EnvMode {
    #[default]
    Local,
    Worktree,
}

impl EnvMode {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("worktree") => EnvMode::Worktree,
            _ => EnvMode::Local,
        }
    }
}

/// `resolveBranchToolbarValue`.
pub fn branch_value(
    env_mode: EnvMode,
    active_worktree: Option<&str>,
    thread_branch: Option<&str>,
    current_git_branch: Option<&str>,
) -> Option<String> {
    if env_mode == EnvMode::Worktree && active_worktree.is_none() {
        thread_branch.or(current_git_branch).map(str::to_owned)
    } else {
        current_git_branch.or(thread_branch).map(str::to_owned)
    }
}

/// `resolveBranchTriggerLabel`.
pub fn trigger_label(
    env_mode: EnvMode,
    active_worktree: Option<&str>,
    branch: Option<&str>,
    branch_is_remote: Option<bool>,
    start_from_origin: bool,
) -> String {
    let Some(branch) = branch else {
        return t("Select ref");
    };
    if env_mode == EnvMode::Worktree && active_worktree.is_none() {
        return if start_from_origin && branch_is_remote == Some(false) {
            t_with("From {branch} (remote)", &[("branch", branch)])
        } else {
            t_with("From {branch}", &[("branch", branch)])
        };
    }
    branch.to_owned()
}

/// `resolveDefaultWorktreeBaseBranch`: only a listed ref qualifies.
pub fn default_worktree_base(refs: &[VcsRef]) -> Option<String> {
    refs.iter()
        .find(|r| r.is_default)
        .or_else(|| refs.iter().find(|r| r.current))
        .map(|r| r.name.clone())
}

/// The picker's status line.
pub fn ref_status_text(
    initial_pending: bool,
    fetching_next: bool,
    shown: usize,
    page: Option<&RefPage>,
) -> Option<String> {
    if initial_pending {
        Some(t("Loading refs..."))
    } else if fetching_next {
        Some(t("Loading more refs..."))
    } else {
        page.filter(|p| p.next_cursor.is_some()).map(|page| {
            t_with(
                "{total, plural, one {Showing {shown} of {total} refs} other {Showing {shown} of {total} refs}}",
                &[("shown", &number(shown)), ("total", &number(page.total_count))],
            )
        })
    }
}

/// `resolveDraftEnvModeAfterBranchChange`.
pub fn env_mode_after_branch_change(
    next_worktree: Option<&str>,
    current_worktree: Option<&str>,
    env_mode: EnvMode,
) -> EnvMode {
    if next_worktree.is_some() || (env_mode == EnvMode::Worktree && current_worktree.is_none()) {
        EnvMode::Worktree
    } else {
        EnvMode::Local
    }
}

// ---------------------------------------------------------------------------------------------
// Git actions
// ---------------------------------------------------------------------------------------------

/// `GitStackedAction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackedAction {
    Commit,
    Push,
    CreatePr,
    CommitPush,
    CommitPushPr,
}

impl StackedAction {
    pub fn as_str(self) -> &'static str {
        match self {
            StackedAction::Commit => "commit",
            StackedAction::Push => "push",
            StackedAction::CreatePr => "create_pr",
            StackedAction::CommitPush => "commit_push",
            StackedAction::CommitPushPr => "commit_push_pr",
        }
    }

    pub fn commits(self) -> bool {
        matches!(
            self,
            StackedAction::Commit | StackedAction::CommitPush | StackedAction::CommitPushPr
        )
    }
}

/// What the quick action does when clicked (`GitQuickAction.kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickKind {
    Run(StackedAction),
    Pull,
    OpenPublish,
    Hint,
}

/// The icon `GitQuickActionIcon` picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionIcon {
    Commit,
    Push,
    Pull,
    Pr,
    Info,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuickAction {
    pub label: String,
    pub kind: QuickKind,
    pub disabled: bool,
    /// Why it is disabled.
    pub hint: Option<String>,
}

impl QuickAction {
    /// `GitQuickActionIcon`: hints carry no action, so their label decides.
    pub fn icon(&self) -> ActionIcon {
        match self.kind {
            QuickKind::OpenPublish => ActionIcon::Push,
            QuickKind::Pull => ActionIcon::Pull,
            QuickKind::Run(StackedAction::Commit) => ActionIcon::Commit,
            QuickKind::Run(StackedAction::Push | StackedAction::CommitPush) => ActionIcon::Push,
            QuickKind::Run(_) => ActionIcon::Pr,
            QuickKind::Hint if self.label == commit_label() => ActionIcon::Commit,
            QuickKind::Hint if self.label == push_label() => ActionIcon::Push,
            QuickKind::Hint => ActionIcon::Info,
        }
    }
}

fn commit_label() -> String {
    t_ctx("Commit", "verb, git action")
}

fn push_label() -> String {
    t_ctx("Push", "verb, git action")
}

/// `resolveQuickAction`.
pub fn quick_action(status: Option<&VcsStatus>, busy: bool) -> QuickAction {
    let run = |label: String, action: StackedAction| QuickAction {
        label,
        kind: QuickKind::Run(action),
        disabled: false,
        hint: None,
    };
    let hint = |label: String, hint: String| QuickAction {
        label,
        kind: QuickKind::Hint,
        disabled: true,
        hint: Some(hint),
    };
    if busy {
        return hint(commit_label(), t("Git action in progress."));
    }
    let Some(status) = status else {
        return hint(commit_label(), t("Git status is unavailable."));
    };
    let term = [("term", status.term().kind())];
    let ahead = status.ahead > 0;
    let behind = status.behind > 0;
    let default_delta = status.ahead_of_default.unwrap_or(status.ahead) > 0;
    let up_to_date = || t("Branch is up to date. No action needed.");
    if status.ref_name.is_none() {
        return hint(
            commit_label(),
            t_with(
                "Create and checkout a ref before pushing or opening a {term, select, mr {merge request} cr {change request} other {pull request}}.",
                &term,
            ),
        );
    }
    if status.has_changes {
        if behind || (!status.has_upstream && !status.has_primary_remote) {
            return run(commit_label(), StackedAction::Commit);
        }
        if status.open_pr || status.is_default_ref {
            return run(t("Commit & push"), StackedAction::CommitPush);
        }
        return run(
            t_with("Commit, push & {term, select, mr {MR} cr {change request} other {PR}}", &term),
            StackedAction::CommitPushPr,
        );
    }
    if !status.has_upstream {
        if !status.has_primary_remote {
            return QuickAction {
                label: t("Publish repository"),
                kind: QuickKind::OpenPublish,
                disabled: false,
                hint: None,
            };
        }
        if !ahead {
            return if status.open_pr {
                hint(commit_label(), up_to_date())
            } else {
                hint(push_label(), t("No local commits to push."))
            };
        }
        if status.open_pr || status.is_default_ref {
            return run(push_label(), StackedAction::Push);
        }
        return run(
            t_with("Push & create {term, select, mr {MR} cr {change request} other {PR}}", &term),
            StackedAction::CreatePr,
        );
    }
    if ahead && behind {
        return hint(
            t("Sync ref"),
            t("Branch has diverged from upstream. Rebase/merge first."),
        );
    }
    if behind {
        return QuickAction {
            label: t("Pull"),
            kind: QuickKind::Pull,
            disabled: false,
            hint: None,
        };
    }
    if ahead {
        if status.open_pr || status.is_default_ref {
            return run(push_label(), StackedAction::Push);
        }
        return run(
            t_with("Push & create {term, select, mr {MR} cr {change request} other {PR}}", &term),
            StackedAction::CreatePr,
        );
    }
    if status.open_pr && status.has_upstream {
        return hint(commit_label(), up_to_date());
    }
    if default_delta && !status.is_default_ref {
        return run(t_with("Create {term, select, mr {MR} cr {change request} other {PR}}", &term), StackedAction::CreatePr);
    }
    hint(commit_label(), up_to_date())
}

/// `GitActionMenuItem.id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuId {
    Commit,
    Push,
    Pr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub id: MenuId,
    pub label: String,
    pub disabled: bool,
}

/// `buildMenuItems`.
pub fn menu_items(status: Option<&VcsStatus>, busy: bool) -> Vec<MenuItem> {
    let Some(status) = status else {
        return Vec::new();
    };
    let has_branch = status.ref_name.is_some();
    let behind = status.behind > 0;
    let default_delta = status.ahead_of_default.unwrap_or(status.ahead) > 0;
    let push_without_upstream = status.has_primary_remote && !status.has_upstream;
    let reachable = status.has_upstream || push_without_upstream;
    let can_commit = !busy && status.has_changes;
    let can_push = !busy && has_branch && !behind && status.ahead > 0 && reachable;
    let can_pr = !busy && has_branch && !status.open_pr && default_delta && !behind && reachable;
    let commit = MenuItem {
        id: MenuId::Commit,
        label: commit_label(),
        disabled: !can_commit,
    };
    if !status.has_primary_remote {
        return vec![commit];
    }
    let push = MenuItem {
        id: MenuId::Push,
        label: push_label(),
        disabled: !can_push,
    };
    if status.open_pr {
        return vec![commit, push];
    }
    vec![
        commit,
        push,
        MenuItem {
            id: MenuId::Pr,
            label: t_with("Create {term, select, mr {MR} cr {change request} other {PR}}", &[("term", status.term().kind())]),
            disabled: !can_pr,
        },
    ]
}

/// `getMenuActionDisabledReason`.
pub fn menu_disabled_reason(item: &MenuItem, status: Option<&VcsStatus>, busy: bool) -> Option<String> {
    if !item.disabled {
        return None;
    }
    if busy {
        return Some(t("Git action in progress."));
    }
    let Some(status) = status else {
        return Some(t("Git status is unavailable."));
    };
    let has_branch = status.ref_name.is_some();
    let behind = status.behind > 0;
    let term = [("term", status.term().kind())];
    Some(match item.id {
        MenuId::Commit if !status.has_changes => t("Worktree is clean. Make changes before committing."),
        MenuId::Commit => t("Commit is currently unavailable."),
        MenuId::Push if !has_branch => t("Detached HEAD: check out a branch before pushing."),
        MenuId::Push if behind => t("Branch is behind upstream. Pull/rebase before pushing."),
        MenuId::Push if !status.has_upstream && !status.has_primary_remote => {
            t("Add an \"origin\" remote before pushing.")
        }
        MenuId::Push if status.ahead == 0 => t("No local commits to push."),
        MenuId::Push => t("Push is currently unavailable."),
        MenuId::Pr if !has_branch => t_with("Detached HEAD: check out a branch before creating a {term, select, mr {merge request} cr {change request} other {pull request}}.", &term),
        MenuId::Pr if !status.has_upstream && !status.has_primary_remote => {
            t_with("Add an \"origin\" remote before creating a {term, select, mr {merge request} cr {change request} other {pull request}}.", &term)
        }
        MenuId::Pr if status.ahead_of_default.unwrap_or(status.ahead) == 0 => {
            t_with("No local commits to include in a {term, select, mr {merge request} cr {change request} other {pull request}}.", &term)
        }
        MenuId::Pr if behind => t_with("Branch is behind upstream. Pull/rebase before creating a {term, select, mr {merge request} cr {change request} other {pull request}}.", &term),
        MenuId::Pr => t_with("Create {term, select, mr {merge request} cr {change request} other {pull request}} is currently unavailable.", &term),
    })
}

/// A notice the options menu shows under its items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuNotice {
    Detached(String),
    Behind,
}

/// The menu's warnings: a detached HEAD, or a clean branch that is only behind.
pub fn menu_notices(status: Option<&VcsStatus>) -> Vec<MenuNotice> {
    let Some(status) = status else {
        return Vec::new();
    };
    let mut notices = Vec::new();
    if status.ref_name.is_none() {
        notices.push(MenuNotice::Detached(t_with(
            "Detached HEAD: create and check out a branch to enable push and {term, select, mr {merge request} cr {change request} other {pull request}} actions.",
            &[("term", status.term().kind())],
        )));
    } else if !status.has_changes && status.behind > 0 && status.ahead == 0 {
        notices.push(MenuNotice::Behind);
    }
    notices
}

/// `canPublishRepository`: a repository with no primary remote yet.
pub fn can_publish(status: Option<&VcsStatus>) -> bool {
    status.is_some_and(|s| s.is_repo && !s.has_primary_remote)
}

/// `hasUsableGitMenuContent` for `buildMenuItems`: the options chevron is disabled when its menu
/// would hold nothing to do or read.
pub fn git_menu_has_content(status: Option<&VcsStatus>) -> bool {
    can_publish(status)
        || !menu_notices(status).is_empty()
        || menu_items(status, false).iter().any(|item| !item.disabled)
}

/// `requiresDefaultBranchConfirmation`.
pub fn requires_default_branch_confirmation(action: StackedAction, is_default: bool) -> bool {
    is_default
        && matches!(
            action,
            StackedAction::Push
                | StackedAction::CreatePr
                | StackedAction::CommitPush
                | StackedAction::CommitPushPr
        )
}

/// `DefaultBranchActionDialogCopy`.
#[derive(Clone, Debug, PartialEq)]
pub struct DialogCopy {
    pub title: String,
    pub description: String,
    pub continue_label: String,
}

/// `resolveDefaultBranchActionDialogCopy`.
pub fn default_branch_copy(
    action: StackedAction,
    branch: &str,
    includes_commit: bool,
    term: Term,
) -> DialogCopy {
    let args = [("branch", branch), ("term", term.kind())];
    match (action, includes_commit) {
        (StackedAction::Push | StackedAction::CommitPush, true) => DialogCopy {
            title: t("Commit & push to default ref?"),
            description: t_with(
                "This action will commit and push changes on \"{branch}\". You can continue on this ref or create a feature ref and run the same action there.",
                &args,
            ),
            continue_label: t_with("Commit & push to {branch}", &args),
        },
        (StackedAction::Push | StackedAction::CommitPush, false) => DialogCopy {
            title: t("Push to default ref?"),
            description: t_with(
                "This action will push local commits on \"{branch}\". You can continue on this ref or create a feature ref and run the same action there.",
                &args,
            ),
            continue_label: t_with("Push to {branch}", &args),
        },
        (_, true) => DialogCopy {
            title: t_with("Commit, push & create {term, select, mr {MR} cr {change request} other {PR}} from default ref?", &args),
            description: t_with(
                "This action will commit, push, and create a {term, select, mr {merge request} cr {change request} other {pull request}} on \"{branch}\". You can continue on this ref or create a feature ref and run the same action there.",
                &args,
            ),
            continue_label: t_with("Commit, push & create {term, select, mr {MR} cr {change request} other {PR}}", &args),
        },
        (_, false) => DialogCopy {
            title: t_with("Push & create {term, select, mr {MR} cr {change request} other {PR}} from default ref?", &args),
            description: t_with(
                "This action will push local commits and create a {term, select, mr {merge request} cr {change request} other {pull request}} on \"{branch}\". You can continue on this ref or create a feature ref and run the same action there.",
                &args,
            ),
            continue_label: t_with("Push & create {term, select, mr {MR} cr {change request} other {PR}}", &args),
        },
    }
}

/// `resolveFeatureBranchUnavailableReason`: the server names a feature branch from the commit it
/// makes, so the action must commit changes.
pub fn feature_branch_unavailable(
    action: StackedAction,
    branch: &str,
    has_changes: bool,
) -> Option<String> {
    let args = [("branch", branch)];
    if !has_changes {
        return Some(t_with(
            "There are no changes to commit, so a feature branch can't be named. Create a branch yourself or continue on {branch}.",
            &args,
        ));
    }
    matches!(action, StackedAction::Push | StackedAction::CreatePr).then(|| {
        t_with(
            "This action doesn't commit your changes, so a feature branch can't be named. Create a branch yourself or continue on {branch}.",
            &args,
        )
    })
}

/// `VcsActionOperation`, for the operations that show progress in the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    RunChangeRequest,
    Pull,
}

/// The label `beginVcsActionState` starts a stacked action with.
pub const RUN_ACTION_LABEL: &str = "Running source control action";

/// `VcsActionState`, with times in milliseconds since an arbitrary origin.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionState {
    pub operation: Operation,
    pub action_id: String,
    pub current_label: String,
    pub current_phase_label: String,
    pub hook_name: Option<String>,
    pub last_output_line: Option<String>,
    pub phase_started_ms: u64,
    pub hook_started_ms: Option<u64>,
    /// `createdBranch` from an `action_failed` event.
    pub created_branch: Option<String>,
}

impl ActionState {
    /// `beginVcsActionState`.
    pub fn begin(operation: Operation, action_id: String, label: &str, now_ms: u64) -> Self {
        Self {
            operation,
            action_id,
            current_label: label.to_owned(),
            current_phase_label: label.to_owned(),
            hook_name: None,
            last_output_line: None,
            phase_started_ms: now_ms,
            hook_started_ms: None,
            created_branch: None,
        }
    }

    /// `applyVcsActionProgressEvent`. Returns the result of an `action_finished` event.
    pub fn apply(&mut self, event: &Value, now_ms: u64) -> Option<Value> {
        let text = |key: &str| event.get(key).and_then(Value::as_str).map(str::to_owned);
        match event.get("kind").and_then(Value::as_str)? {
            "action_started" => {
                self.operation = Operation::RunChangeRequest;
                self.phase_started_ms = now_ms;
                self.hook_started_ms = None;
                self.hook_name = None;
                self.last_output_line = None;
            }
            "phase_started" => {
                let label = text("label").unwrap_or_default();
                self.current_label = label.clone();
                self.current_phase_label = label;
                self.phase_started_ms = now_ms;
                self.hook_started_ms = None;
                self.hook_name = None;
                self.last_output_line = None;
            }
            "hook_started" => {
                let hook = text("hookName").unwrap_or_default();
                self.current_label = format!("Running {hook}...");
                self.hook_name = Some(hook);
                self.hook_started_ms = Some(now_ms);
                self.last_output_line = None;
            }
            "hook_output" => self.last_output_line = text("text"),
            "hook_finished" => {
                self.current_label = self.current_phase_label.clone();
                self.hook_name = None;
                self.hook_started_ms = None;
                self.last_output_line = None;
            }
            "action_finished" => return event.get("result").cloned(),
            "action_failed" => self.created_branch = text("createdBranch"),
            _ => {}
        }
        None
    }
}

/// `GitActionProgressPresentation`.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub status: String,
    pub output: Option<String>,
    pub started_ms: u64,
}

/// `resolveGitActionProgressPresentation`: only stacked actions and pulls show progress.
pub fn progress(state: Option<&ActionState>) -> Option<Progress> {
    let state = state?;
    let pull = state.operation == Operation::Pull;
    let label = state.current_label.trim();
    let status = match &state.hook_name {
        _ if label.is_empty() || label == RUN_ACTION_LABEL => {
            t(if pull { "Pulling latest changes..." } else { "Starting source control action..." })
        }
        // `vcsActionLabelText`: the hook line is ours, a phase label is the server's.
        Some(hook) if label == format!("Running {hook}...") => t_with("Running {hook}...", &[("hook", hook)]),
        _ => label.to_owned(),
    };
    let output = state
        .last_output_line
        .as_deref()
        .map(str::trim)
        .filter(|o| !pull && !o.is_empty())
        .map(str::to_owned);
    Some(Progress {
        status,
        output,
        started_ms: if pull {
            state.phase_started_ms
        } else {
            state.hook_started_ms.unwrap_or(state.phase_started_ms)
        },
    })
}

/// `formatGitActionElapsed`.
pub fn format_elapsed(started_ms: u64, now_ms: u64) -> String {
    let seconds = now_ms.saturating_sub(started_ms) / 1000;
    if seconds < 60 {
        t_with("{seconds}s", &[("seconds", &number(seconds))])
    } else {
        t_with(
            "{minutes}m {seconds}s",
            &[("minutes", &number(seconds / 60)), ("seconds", &number(seconds % 60))],
        )
    }
}

/// The inline success a finished action shows in place of the quick action for 10s.
#[derive(Clone, Debug, PartialEq)]
pub struct Success {
    pub title: String,
    pub description: Option<String>,
}

/// `GIT_ACTION_SUCCESS_VISIBLE_MS`.
pub const SUCCESS_VISIBLE_MS: u64 = 10_000;

/// What a `GitRunStackedActionResult` shows: "Created PR" for a new one, else the server's toast.
pub fn stacked_success(result: &Value, term: Term) -> Success {
    if result.pointer("/pr/status").and_then(Value::as_str) == Some("created") {
        return Success {
            title: t_with("Created {term, select, mr {MR} cr {change request} other {PR}}", &[("term", term.kind())]),
            description: None,
        };
    }
    Success {
        title: result
            .pointer("/toast/title")
            .and_then(Value::as_str)
            .map_or_else(|| t("Done"), str::to_owned),
        description: result
            .pointer("/toast/description")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

/// `resolveThreadBranchUpdate`: a branch the action created, for the thread to follow.
pub fn created_branch(result: &Value) -> Option<String> {
    (result.pointer("/branch/status").and_then(Value::as_str) == Some("created"))
        .then(|| result.pointer("/branch/name").and_then(Value::as_str))
        .flatten()
        .map(str::to_owned)
}

/// `commit.status === "created"`.
pub fn committed(result: &Value) -> bool {
    result.pointer("/commit/status").and_then(Value::as_str) == Some("created")
}

/// `VcsPullResult`'s inline success.
pub fn pull_success(result: &Value) -> Success {
    let ref_name = result
        .get("refName")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if result.get("status").and_then(Value::as_str) == Some("pulled") {
        let description = match result.get("upstreamRef").and_then(Value::as_str) {
            Some(upstream) => t_with("Updated {ref} from {upstream}", &[("ref", ref_name), ("upstream", upstream)]),
            None => t_with("Updated {ref} from upstream", &[("ref", ref_name)]),
        };
        Success {
            title: t("Pulled"),
            description: Some(description),
        }
    } else {
        Success {
            title: t("Already up to date"),
            description: Some(t_with("{ref} is already synchronized.", &[("ref", ref_name)])),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// The tagged error inside an RPC failure (`rpc failure: <cause>`), if one can be found.
pub(crate) fn failure_error(raw: &str) -> Option<Value> {
    let json = raw.strip_prefix("rpc failure: ").unwrap_or(raw);
    let cause: Value = serde_json::from_str(json).ok()?;
    fn find(value: &Value) -> Option<&Value> {
        match value {
            Value::Object(map) => {
                if let Some(tag) = map.get("_tag").and_then(Value::as_str)
                    && tag.ends_with("Error")
                {
                    return Some(value);
                }
                if let Some(error) = map.get("error").and_then(find) {
                    return Some(error);
                }
                map.values().find_map(find)
            }
            Value::Array(items) => items.iter().find_map(find),
            _ => None,
        }
    }
    find(&cause).cloned()
}

/// `thrownErrorMessage`: the message the error class formats, else the text as it came.
pub fn error_message(raw: &str) -> String {
    let Some(error) = failure_error(raw) else {
        return raw.strip_prefix("rpc failure: ").unwrap_or(raw).to_owned();
    };
    let field = |key: &str| error.get(key).and_then(Value::as_str).unwrap_or_default();
    match field("_tag") {
        "GitCommandError" => {
            let reason = error
                .get("reason")
                .and_then(Value::as_str)
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            format!(
                "Git command failed in {} ({}): {}{reason}",
                field("operation"),
                field("cwd"),
                field("detail")
            )
        }
        "GitManagerError" => format!(
            "Git manager failed in {}: {}",
            field("operation"),
            field("detail")
        ),
        "TextGenerationError" => format!(
            "Text generation failed in {}: {}",
            field("operation"),
            field("detail")
        ),
        "SourceControlProviderError" => format!(
            "Source control provider {} failed in {}: {}",
            field("provider"),
            field("operation"),
            field("detail")
        ),
        _ if !field("message").is_empty() => field("message").to_owned(),
        _ if !field("detail").is_empty() => field("detail").to_owned(),
        _ => t("An error occurred."),
    }
}

/// `toBranchActionErrorMessage`: a Git failure shows its sanitized detail.
pub fn branch_error_message(raw: &str) -> String {
    match failure_error(raw) {
        Some(error) if error.get("_tag").and_then(Value::as_str) == Some("GitCommandError") => {
            let detail = error.get("detail").and_then(Value::as_str).unwrap_or_default();
            match error.get("reason").and_then(Value::as_str) {
                Some(reason) => format!("{detail} ({reason})"),
                None => detail.to_owned(),
            }
        }
        _ => error_message(raw),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn r(name: &str) -> VcsRef {
        VcsRef {
            name: name.into(),
            ..VcsRef::default()
        }
    }

    #[test]
    fn new_ref_names_lose_their_whitespace() {
        assert_eq!(sanitize_new_ref_name("  my  new\tbranch "), "my-new-branch");
        assert_eq!(local_name_from_remote("origin/feature/x", Some("origin")), "feature/x");
        assert_eq!(local_name_from_remote("upstream/x", None), "x");
        assert_eq!(local_name_from_remote("plain", None), "plain");
    }

    #[test]
    fn the_picker_filters_refs_and_offers_to_create_new_ones() {
        let refs = vec![r("main"), r("feature/login"), r("fix-bug")];
        assert_eq!(picker_items(&refs, "", true).len(), 3);
        assert_eq!(
            picker_items(&refs, "LOG", true),
            vec![
                PickerItem::Ref("feature/login".into()),
                PickerItem::Create("LOG".into())
            ]
        );
        // "fix bug" sanitizes to "fix-bug", which exists: no create row.
        assert_eq!(
            picker_items(&refs, "fix bug", true),
            vec![PickerItem::Ref("fix-bug".into())]
        );
        assert_eq!(picker_items(&refs, "zzz", false), vec![]);
    }

    #[test]
    fn badges_name_the_most_important_fact() {
        let mut main = r("main");
        main.current = true;
        main.is_default = true;
        assert_eq!(ref_badge(&main, Some("/p")).as_deref(), Some("current"));
        let mut other = r("x");
        other.worktree_path = Some("/wt".into());
        assert_eq!(ref_badge(&other, Some("/p")).as_deref(), Some("worktree"));
        other.worktree_path = Some("/p".into());
        other.is_remote = true;
        assert_eq!(ref_badge(&other, Some("/p")).as_deref(), Some("remote"));
        assert_eq!(ref_badge(&r("y"), None), None);
    }

    #[test]
    fn a_ref_checked_out_elsewhere_moves_the_thread_there() {
        let mut elsewhere = r("feature");
        elsewhere.worktree_path = Some("/wt/feature".into());
        let target = selection_target("/repo", Some("/repo"), None, &elsewhere);
        assert!(target.reuse_existing_worktree);
        assert_eq!(target.next_worktree_path.as_deref(), Some("/wt/feature"));
        assert_eq!(target.checkout_cwd, "/wt/feature");
        // The project's own checkout keeps the thread at the root.
        let mut own = r("main");
        own.worktree_path = Some("/repo".into());
        let target = selection_target("/repo/app", None, None, &own);
        assert_eq!(target.next_worktree_path, None);
        // A default ref from a worktree goes back to the project root.
        let mut main = r("main");
        main.is_default = true;
        let target = selection_target("/repo", None, Some("/wt/x"), &main);
        assert_eq!((target.checkout_cwd.as_str(), target.next_worktree_path), ("/repo", None));
        let target = selection_target("/repo", None, Some("/wt/x"), &r("dev"));
        assert_eq!(target.checkout_cwd, "/wt/x");
        assert!(target.stays_in_active_checkout);
    }

    #[test]
    fn worktree_drafts_show_their_base() {
        assert_eq!(
            trigger_label(EnvMode::Worktree, None, Some("main"), Some(false), true),
            "From main (remote)"
        );
        assert_eq!(
            trigger_label(EnvMode::Worktree, None, Some("main"), None, false),
            "From main"
        );
        assert_eq!(trigger_label(EnvMode::Local, None, None, None, false), "Select ref");
        assert_eq!(
            branch_value(EnvMode::Worktree, None, Some("base"), Some("cur")).as_deref(),
            Some("base")
        );
        assert_eq!(
            branch_value(EnvMode::Local, None, Some("base"), Some("cur")).as_deref(),
            Some("cur")
        );
        let mut current = r("dev");
        current.current = true;
        let mut main = r("main");
        main.is_default = true;
        assert_eq!(default_worktree_base(&[current.clone(), main]).as_deref(), Some("main"));
        assert_eq!(default_worktree_base(&[current]).as_deref(), Some("dev"));
    }

    #[test]
    fn pages_merge_and_report_what_is_shown() {
        let mut page = RefPage::parse(&json!({
            "refs": [{"name": "a", "current": true, "isDefault": false, "worktreePath": null}],
            "nextCursor": 1, "totalCount": 2, "isRepo": true, "hasPrimaryRemote": false
        }));
        assert_eq!(
            ref_status_text(false, false, 1, Some(&page)).as_deref(),
            Some("Showing 1 of 2 refs")
        );
        page.extend(RefPage::parse(&json!({
            "refs": [{"name": "b", "current": false, "isDefault": true, "worktreePath": null}],
            "nextCursor": null, "totalCount": 2
        })));
        assert_eq!(page.refs.len(), 2);
        assert_eq!(ref_status_text(false, false, 2, Some(&page)), None);
        assert_eq!(
            ref_status_text(true, false, 0, None).as_deref(),
            Some("Loading refs...")
        );
    }

    fn status(value: Value) -> VcsStatus {
        VcsStatus::parse(&value)
    }

    #[test]
    fn the_quick_action_follows_the_branch_state() {
        let local = status(json!({"local": {"refName": "master", "hasWorkingTreeChanges": true}}));
        let action = quick_action(Some(&local), false);
        assert_eq!(action.kind, QuickKind::Run(StackedAction::Commit));
        assert_eq!(action.icon(), ActionIcon::Commit);
        assert!(quick_action(Some(&local), true).disabled);
        let publish = status(json!({"local": {"refName": "master", "isRepo": true}}));
        assert_eq!(quick_action(Some(&publish), false).kind, QuickKind::OpenPublish);
        let behind = status(json!({
            "local": {"refName": "f", "hasPrimaryRemote": true},
            "remote": {"hasUpstream": true, "behindCount": 2}
        }));
        assert_eq!(quick_action(Some(&behind), false).kind, QuickKind::Pull);
    }

    #[test]
    fn the_options_menu_lists_what_the_remote_allows() {
        let local = status(json!({"local": {"refName": "master", "hasWorkingTreeChanges": true, "isRepo": true}}));
        let items = menu_items(Some(&local), false);
        assert_eq!(items.len(), 1);
        assert!(!items[0].disabled);
        assert!(can_publish(Some(&local)));
        let github = status(json!({
            "local": {"refName": "f", "hasPrimaryRemote": true,
                "sourceControlProvider": {"kind": "github"}},
            "remote": {"hasUpstream": true, "aheadCount": 0}
        }));
        let items = menu_items(Some(&github), false);
        assert_eq!(
            items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            vec!["Commit", "Push", "Create PR"]
        );
        assert_eq!(
            menu_disabled_reason(&items[0], Some(&github), false).as_deref(),
            Some("Worktree is clean. Make changes before committing.")
        );
        assert_eq!(
            menu_disabled_reason(&items[1], Some(&github), false).as_deref(),
            Some("No local commits to push.")
        );
        assert_eq!(
            menu_disabled_reason(&items[2], Some(&github), false).as_deref(),
            Some("No local commits to include in a pull request.")
        );
        assert!(!git_menu_has_content(Some(&github)));
    }

    #[test]
    fn default_branch_actions_ask_first() {
        assert!(requires_default_branch_confirmation(StackedAction::CommitPush, true));
        assert!(!requires_default_branch_confirmation(StackedAction::Commit, true));
        assert!(!requires_default_branch_confirmation(StackedAction::Push, false));
        let copy = default_branch_copy(StackedAction::CommitPush, "main", true, Term::Pr);
        assert_eq!(copy.title, "Commit & push to default ref?");
        assert_eq!(copy.continue_label, "Commit & push to main");
        let copy = default_branch_copy(StackedAction::CreatePr, "main", false, Term::Mr);
        assert_eq!(copy.title, "Push & create MR from default ref?");
        assert!(feature_branch_unavailable(StackedAction::CommitPush, "main", true).is_none());
        assert!(feature_branch_unavailable(StackedAction::Push, "main", true).is_some());
    }

    #[test]
    fn progress_shows_the_phase_and_the_hook_output() {
        let mut state = ActionState::begin(Operation::RunChangeRequest, "a".into(), RUN_ACTION_LABEL, 0);
        assert_eq!(
            progress(Some(&state)).unwrap().status,
            "Starting source control action..."
        );
        state.apply(
            &json!({"kind": "phase_started", "phase": "commit", "label": "Generating commit message..."}),
            1000,
        );
        let shown = progress(Some(&state)).unwrap();
        assert_eq!(shown.status, "Generating commit message...");
        assert_eq!(shown.started_ms, 1000);
        state.apply(&json!({"kind": "hook_started", "hookName": "pre-commit"}), 2000);
        state.apply(&json!({"kind": "hook_output", "text": " lint ok "}), 2500);
        let shown = progress(Some(&state)).unwrap();
        assert_eq!(shown.status, "Running pre-commit...");
        assert_eq!(shown.output.as_deref(), Some("lint ok"));
        assert_eq!(shown.started_ms, 2000);
        state.apply(&json!({"kind": "hook_finished", "hookName": "pre-commit"}), 3000);
        assert_eq!(progress(Some(&state)).unwrap().status, "Generating commit message...");
        let result = state.apply(&json!({"kind": "action_finished", "result": {"x": 1}}), 4000);
        assert_eq!(result, Some(json!({"x": 1})));
        let pull = ActionState::begin(Operation::Pull, "p".into(), "Pulling", 5);
        assert_eq!(progress(Some(&pull)).unwrap().status, "Pulling");
        assert_eq!(format_elapsed(0, 1999), "1s");
        assert_eq!(format_elapsed(0, 75_000), "1m 15s");
    }

    #[test]
    fn results_read_as_the_web_shows_them() {
        let created = json!({"pr": {"status": "created"}, "toast": {"title": "Pushed"}});
        assert_eq!(stacked_success(&created, Term::Pr).title, "Created PR");
        let commit = json!({"pr": {"status": "skipped_not_requested"},
            "commit": {"status": "created"},
            "branch": {"status": "created", "name": "feat/x"},
            "toast": {"title": "Committed abc123", "description": "Add clamp"}});
        let success = stacked_success(&commit, Term::Pr);
        assert_eq!(success.title, "Committed abc123");
        assert_eq!(success.description.as_deref(), Some("Add clamp"));
        assert!(committed(&commit));
        assert_eq!(created_branch(&commit).as_deref(), Some("feat/x"));
        let pulled = json!({"status": "pulled", "refName": "main", "upstreamRef": "origin/main"});
        assert_eq!(
            pull_success(&pulled).description.as_deref(),
            Some("Updated main from origin/main")
        );
    }

    #[test]
    fn failures_read_like_their_error_class() {
        let raw = r#"rpc failure: {"_tag":"Fail","error":{"_tag":"TextGenerationError","operation":"generateCommitMessage","detail":"model unavailable"}}"#;
        assert_eq!(
            error_message(raw),
            "Text generation failed in generateCommitMessage: model unavailable"
        );
        let git = r#"rpc failure: [{"_tag":"Fail","error":{"_tag":"GitCommandError","operation":"switchRef","command":"git","cwd":"/r","detail":"pathspec 'x' did not match","reason":"ref_not_found"}}]"#;
        assert_eq!(branch_error_message(git), "pathspec 'x' did not match (ref_not_found)");
        assert!(error_message(git).starts_with("Git command failed in switchRef (/r)"));
        assert_eq!(error_message("Not connected"), "Not connected");
    }
}
