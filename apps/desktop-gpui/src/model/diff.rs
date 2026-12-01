//! `review.getDiffPreview` results flattened into display lines for a virtualized list, and the
//! Diff panel's choices (`diffPanelStore`): which changes it shows, the thread's turns
//! (`ThreadCheckpointSummary`), the branch's commits and the comparison targets
//! (`baseRefChoices.ts`).

use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Change {
    #[default]
    Modified,
    Added,
    Deleted,
    Renamed,
}

impl Change {
    /// `ReviewDiffChangeType`; older servers omit it.
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("new") => Change::Added,
            Some("deleted") => Change::Deleted,
            Some("rename-pure" | "rename-changed") => Change::Renamed,
            _ => Change::Modified,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileStat {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    pub change: Change,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DiffLine {
    File { index: usize, expanded: bool },
    Hunk(String),
    Added(String),
    Removed(String),
    Context(String),
    Note(String),
    /// The split view's row: an old line beside a new one; both sides of a context line.
    Pair {
        old: Option<String>,
        new: Option<String>,
        context: bool,
    },
}

/// The split view of unified lines: removals sit beside the additions that follow them.
pub fn pair_lines(lines: &[DiffLine]) -> Vec<DiffLine> {
    let mut out = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    let mut added: Vec<String> = Vec::new();
    let flush = |out: &mut Vec<DiffLine>, removed: &mut Vec<String>, added: &mut Vec<String>| {
        let rows = removed.len().max(added.len());
        let mut old = removed.drain(..);
        let mut new = added.drain(..);
        for _ in 0..rows {
            out.push(DiffLine::Pair {
                old: old.next(),
                new: new.next(),
                context: false,
            });
        }
    };
    for line in lines {
        match line {
            DiffLine::Removed(text) => {
                if !added.is_empty() {
                    flush(&mut out, &mut removed, &mut added);
                }
                removed.push(text.clone());
            }
            DiffLine::Added(text) => added.push(text.clone()),
            DiffLine::Context(text) => {
                flush(&mut out, &mut removed, &mut added);
                out.push(DiffLine::Pair {
                    old: Some(text.clone()),
                    new: Some(text.clone()),
                    context: true,
                });
            }
            other => {
                flush(&mut out, &mut removed, &mut added);
                out.push(other.clone());
            }
        }
    }
    flush(&mut out, &mut removed, &mut added);
    out
}

#[derive(Clone, Debug, Default)]
pub struct DiffPreview {
    pub base_ref: Option<String>,
    pub head_ref: Option<String>,
    pub files: Vec<FileStat>,
    /// Unified diff text per file path.
    pub patches: Vec<(String, String)>,
    pub truncated: bool,
    /// The source's own facts the panel reads (`ReviewDiffPreviewSource`).
    pub source: SourceInfo,
}

/// What the Diff panel needs from a `ReviewDiffPreviewSource` beyond its files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceInfo {
    /// `working-tree`, `branch-range` or `commit`.
    pub kind: String,
    pub id: String,
    pub commit_subject: Option<String>,
    pub merge_base: Option<String>,
    /// `patchesDeferred`: the files come without their patches, read one by one.
    pub deferred: bool,
    /// `ReviewDiffPreviewResult.incomplete`: untracked files are still being listed.
    pub incomplete: bool,
    pub cwd: Option<String>,
    /// Each file's `previousPath` and raw `changeType`, for reading its patch.
    pub previous: HashMap<String, (Option<String>, Option<String>)>,
}

impl DiffPreview {
    /// Reads the branch-range source (the web's "Changes" view), else the first source.
    pub fn parse(result: &Value) -> Option<Self> {
        Self::parse_kind(result, "branch-range")
    }

    /// Reads the source of `kind`, else the first source.
    pub fn parse_kind(result: &Value, kind: &str) -> Option<Self> {
        let sources = result.get("sources")?.as_array()?;
        let source = sources
            .iter()
            .find(|s| s.get("kind").and_then(Value::as_str) == Some(kind))
            .or_else(|| sources.first())?;
        let text = |key: &str| source.get(key).and_then(Value::as_str).map(str::to_owned);
        let previous = source
            .get("files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|f| {
                        Some((
                            f.get("path")?.as_str()?.to_owned(),
                            (
                                f.get("previousPath").and_then(Value::as_str).map(str::to_owned),
                                f.get("changeType").and_then(Value::as_str).map(str::to_owned),
                            ),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let info = SourceInfo {
            kind: text("kind").unwrap_or_default(),
            id: text("id").unwrap_or_default(),
            commit_subject: text("commitSubject"),
            merge_base: text("mergeBase"),
            deferred: source.get("patchesDeferred").and_then(Value::as_bool) == Some(true),
            incomplete: result.get("incomplete").and_then(Value::as_bool) == Some(true),
            cwd: result.get("cwd").and_then(Value::as_str).map(str::to_owned),
            previous,
        };
        let files = source
            .get("files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|f| {
                        Some(FileStat {
                            path: f.get("path")?.as_str()?.to_owned(),
                            additions: f.get("additions").and_then(Value::as_f64).unwrap_or(0.)
                                as u64,
                            deletions: f.get("deletions").and_then(Value::as_f64).unwrap_or(0.)
                                as u64,
                            change: Change::parse(f.get("changeType").and_then(Value::as_str)),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let diff = source.get("diff").and_then(Value::as_str).unwrap_or("");
        Some(Self {
            base_ref: source
                .get("baseRef")
                .and_then(Value::as_str)
                .map(str::to_owned),
            head_ref: source
                .get("headRef")
                .and_then(Value::as_str)
                .map(str::to_owned),
            files,
            patches: split_patches(diff),
            truncated: source.get("truncated").and_then(Value::as_bool) == Some(true),
            source: info,
        })
    }

    /// The patches come file by file (`lazySource`): deferred, or cut short while files list.
    pub fn lazy(&self) -> bool {
        (self.source.deferred || self.truncated) && !self.files.is_empty()
    }

    /// A pull request's unified patch (`PullRequestDiffResult.patch`) as files with their counts,
    /// each file's kind of change read from its git header.
    pub fn from_patch(patch: &str, truncated: bool) -> Self {
        let mut files: Vec<FileStat> = Vec::new();
        let mut in_hunks = false;
        for line in patch.lines() {
            if let Some(rest) = line.strip_prefix("diff --git ") {
                in_hunks = false;
                let path = rest
                    .rsplit_once(" b/")
                    .map(|(_, b)| b.to_owned())
                    .unwrap_or_else(|| rest.to_owned());
                files.push(FileStat {
                    path,
                    additions: 0,
                    deletions: 0,
                    change: Change::Modified,
                });
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if line.starts_with("@@") {
                in_hunks = true;
            } else if in_hunks {
                if line.starts_with('+') {
                    file.additions += 1;
                } else if line.starts_with('-') {
                    file.deletions += 1;
                }
            } else if line.starts_with("new file mode") {
                file.change = Change::Added;
            } else if line.starts_with("deleted file mode") {
                file.change = Change::Deleted;
            } else if line.starts_with("rename from") {
                file.change = Change::Renamed;
            } else if let Some(path) = line.strip_prefix("+++ b/") {
                file.path = path.to_owned();
            }
        }
        Self {
            base_ref: None,
            head_ref: None,
            files,
            patches: split_patches(patch),
            truncated,
            source: SourceInfo::default(),
        }
    }

    pub fn totals(&self) -> (u64, u64) {
        self.files
            .iter()
            .fold((0, 0), |(a, d), f| (a + f.additions, d + f.deletions))
    }

    pub fn lines(&self, expanded: &HashSet<String>) -> Vec<DiffLine> {
        self.lines_with(expanded, None)
    }

    /// The lines with each lazily read file's patch (`useReviewFilePatches`) in place of the
    /// preview's own; a file whose patch has not arrived shows as its header alone.
    pub fn lines_with(
        &self,
        expanded: &HashSet<String>,
        loaded: Option<&HashMap<String, FilePatch>>,
    ) -> Vec<DiffLine> {
        let mut lines = Vec::new();
        if self.truncated && loaded.is_none() {
            lines.push(DiffLine::Note(
                "This diff is too large to show in full.".into(),
            ));
        }
        for (index, file) in self.files.iter().enumerate() {
            let patch = match loaded {
                Some(loaded) => match loaded.get(&file.path) {
                    Some(FilePatch::Ready { patch, .. }) => Some(patch.as_str()),
                    // Still on its way, or failed: the header carries the state.
                    _ => {
                        lines.push(DiffLine::File {
                            index,
                            expanded: false,
                        });
                        continue;
                    }
                },
                None => self
                    .patches
                    .iter()
                    .find(|(path, _)| *path == file.path)
                    .map(|(_, patch)| patch.as_str()),
            };
            let open = expanded.contains(&file.path);
            lines.push(DiffLine::File {
                index,
                expanded: open,
            });
            if !open {
                continue;
            }
            match patch.filter(|patch| !patch.is_empty()) {
                Some(patch) => {
                    for line in patch.lines() {
                        lines.push(if line.starts_with("@@") {
                            DiffLine::Hunk(line.to_owned())
                        } else if let Some(rest) = line.strip_prefix('+') {
                            DiffLine::Added(rest.to_owned())
                        } else if let Some(rest) = line.strip_prefix('-') {
                            DiffLine::Removed(rest.to_owned())
                        } else {
                            DiffLine::Context(line.strip_prefix(' ').unwrap_or(line).to_owned())
                        });
                    }
                }
                None => lines.push(DiffLine::Note("No textual changes to show.".into())),
            }
        }
        lines
    }
}

/// One lazily read file's patch (`fileStates`).
#[derive(Clone, Debug, PartialEq)]
pub enum FilePatch {
    Loading,
    Ready { patch: String, truncated: bool },
    Failed,
}

/// `INITIAL_FILE_COUNT`, and the batch the loading boundary asks for.
pub const FILE_BATCH: usize = 4;

/// `sortedReviewFiles`: paths in numeric, case-blind order, numbers before letters as
/// `Intl.Collator(…, { numeric: true, sensitivity: "base" })` puts them.
pub fn sort_files(files: &mut [FileStat]) {
    /// Runs of digits by their value (kind 0), and of other characters lowercased (kind 1).
    fn key(path: &str) -> Vec<(u8, u64, String)> {
        let mut parts = Vec::new();
        let mut digits = String::new();
        let mut text = String::new();
        for c in path.chars() {
            if c.is_ascii_digit() {
                if !text.is_empty() {
                    parts.push((1, 0, std::mem::take(&mut text)));
                }
                digits.push(c);
            } else {
                if !digits.is_empty() {
                    parts.push((0, digits.parse().unwrap_or(0), String::new()));
                    digits.clear();
                }
                text.extend(c.to_lowercase());
            }
        }
        if !text.is_empty() {
            parts.push((1, 0, text));
        }
        if !digits.is_empty() {
            parts.push((0, digits.parse().unwrap_or(0), String::new()));
        }
        parts
    }
    files.sort_by_cached_key(|file| key(&file.path));
}

/// `CHECKPOINT_DIFF_TRUNCATED_MARKER`.
pub const TRUNCATED_MARKER: &str = "\n\n[truncated]";

/// What the Diff panel shows (`DiffPanelSelection`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    /// "Changes": the branch against its base (`Automatic` when `None`).
    Branch { base: Option<String> },
    /// "Uncommitted": the working tree.
    Unstaged,
    /// One of the branch's commits.
    Commit { sha: String, base: Option<String> },
    /// A turn's checkpoint diff.
    Turn { run_id: String },
    /// One tool call's recorded change (`kind: "tool-call"`), read again when its revision moves.
    ToolCall {
        thread_id: String,
        item_id: String,
        revision: String,
    },
}

impl Default for Selection {
    fn default() -> Self {
        Selection::Branch { base: None }
    }
}

impl Selection {
    pub fn is_git(&self) -> bool {
        !matches!(self, Selection::Turn { .. } | Selection::ToolCall { .. })
    }

    /// The comparison target the branch scopes keep (`branchBaseRefByThreadKey`).
    pub fn base(&self) -> Option<&str> {
        match self {
            Selection::Branch { base } | Selection::Commit { base, .. } => base.as_deref(),
            _ => None,
        }
    }
}

/// A completed turn's checkpoint (`ThreadCheckpointSummary`).
#[derive(Clone, Debug, PartialEq)]
pub struct TurnSummary {
    pub run_id: String,
    pub turn_count: u64,
    pub completed_at: String,
}

/// `deriveThreadCheckpointSummaries`, newest turn first (`orderedTurnDiffSummaries`).
pub fn turn_summaries(checkpoints: &[Value]) -> Vec<TurnSummary> {
    let mut turns: Vec<TurnSummary> = checkpoints
        .iter()
        .filter_map(|checkpoint| {
            Some(TurnSummary {
                run_id: checkpoint.get("runId")?.as_str()?.to_owned(),
                turn_count: checkpoint.get("appRunOrdinal")?.as_u64()?,
                completed_at: checkpoint
                    .get("capturedAt")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
        .collect();
    turns.sort_by(|a, b| {
        b.turn_count
            .cmp(&a.turn_count)
            .then_with(|| b.completed_at.cmp(&a.completed_at))
    });
    // One summary per run: the newest checkpoint of a turn stands for it.
    let mut seen = HashSet::new();
    turns.retain(|turn| seen.insert(turn.run_id.clone()));
    turns
}

/// One patch of a turn diff (`TurnDiffSection`): the thread folder's own, or a tracked
/// repository's, whose file paths are relative to `relative_path`.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnSection {
    pub key: String,
    pub name: String,
    pub repository_path: Option<String>,
    pub relative_path: String,
    pub diff: String,
}

/// `turnDiffSections`: the thread folder's patch first, then each repository's; empty patches
/// are left out.
pub fn turn_sections(diff: &Value, root_name: &str) -> Vec<TurnSection> {
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut sections = Vec::new();
    let own = text(diff, "diff");
    if !own.trim().is_empty() {
        sections.push(TurnSection {
            key: ".".into(),
            name: root_name.to_owned(),
            repository_path: None,
            relative_path: String::new(),
            diff: own,
        });
    }
    for repository in diff.get("repositories").and_then(Value::as_array).into_iter().flatten() {
        let patch = text(repository, "diff");
        let path = text(repository, "repositoryPath");
        if patch.trim().is_empty() || path.is_empty() {
            continue;
        }
        sections.push(TurnSection {
            key: path.clone(),
            name: text(repository, "name"),
            repository_path: Some(path),
            relative_path: text(repository, "relativePath"),
            diff: patch,
        });
    }
    sections
}

/// `repositoryFilePath`.
pub fn repository_file_path(relative_path: &str, path: &str) -> String {
    if relative_path.is_empty() || relative_path == "." {
        path.to_owned()
    } else {
        format!("{relative_path}/{path}")
    }
}

/// `repositorySectionForPath`: the innermost repository a thread-relative path is in, and the
/// path inside it; `None` for the thread folder's own files.
pub fn section_for_path<'a>(sections: &'a [TurnSection], path: &str) -> Option<(&'a TurnSection, String)> {
    let mut found: Option<(&TurnSection, String)> = None;
    for section in sections {
        if section.repository_path.is_none() || section.relative_path.is_empty() {
            continue;
        }
        let Some(rest) = path.strip_prefix(&format!("{}/", section.relative_path)) else { continue };
        if found.as_ref().is_none_or(|(f, _)| section.relative_path.len() > f.relative_path.len()) {
            found = Some((section, rest.to_owned()));
        }
    }
    found
}

impl DiffPreview {
    /// `getRenderablePatchSections`: each section's files, named from the thread's folder.
    /// Truncated when the last section's patch was cut (`CHECKPOINT_DIFF_TRUNCATED_MARKER`).
    pub fn from_sections(sections: &[&TurnSection]) -> Self {
        let truncated = sections.last().is_some_and(|s| s.diff.ends_with(TRUNCATED_MARKER));
        let mut preview = Self { truncated, ..Default::default() };
        for section in sections {
            let part = Self::from_patch(section.diff.trim_end_matches(TRUNCATED_MARKER), false);
            let named = |path: String| repository_file_path(&section.relative_path, &path);
            preview.files.extend(part.files.into_iter().map(|f| FileStat { path: named(f.path), ..f }));
            preview.patches.extend(part.patches.into_iter().map(|(path, patch)| (named(path), patch)));
        }
        preview
    }
}

/// A repository whose uncommitted and branch changes the panel can read (`ThreadGitRepository`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRepository {
    pub repository_path: String,
    pub name: String,
    pub cwd: String,
}

/// `threadGitRepositories`: the repositories the thread changed first, then the rest of its
/// task folder's worktrees, or of the project's tracked Git folders when it runs in place. A
/// changed repository takes the folder it is reached in now.
pub fn git_repositories(changed: Vec<GitRepository>, reached: Vec<GitRepository>) -> Vec<GitRepository> {
    if reached.is_empty() {
        return changed;
    }
    let listed: HashSet<String> = changed.iter().map(|r| r.repository_path.clone()).collect();
    let mut out: Vec<GitRepository> = changed
        .into_iter()
        .map(|r| reached.iter().find(|x| x.repository_path == r.repository_path).cloned().unwrap_or(r))
        .collect();
    out.extend(reached.into_iter().filter(|r| !listed.contains(&r.repository_path)));
    out
}

/// What a thread reaches besides what it changed: its task folder's worktrees
/// (`workspace.taskFolder`), else the project's tracked Git folders (`workspace.listFolders`)
/// but the thread's own.
pub fn reached_repositories(task_folder: Option<&Value>, folders: Option<&Value>, thread_cwd: Option<&str>) -> Vec<GitRepository> {
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    if let Some(task) = task_folder.filter(|t| !t.is_null()) {
        return task
            .get("repositories")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| {
                Some(GitRepository {
                    repository_path: text(r, "repositoryPath")?,
                    name: text(r, "name")?,
                    cwd: text(r, "worktreePath")?,
                })
            })
            .collect();
    }
    folders
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|f| f.get("state").and_then(Value::as_str) == Some("git"))
        .filter_map(|f| {
            let path = text(f, "path")?;
            (Some(path.as_str()) != thread_cwd).then(|| GitRepository { name: text(f, "name").unwrap_or_default(), cwd: path.clone(), repository_path: path })
        })
        .collect()
}

/// One of the branch's commits (`ReviewBranchCommitsResult`).
#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub committed_at: String,
}

pub fn parse_commits(value: &Value) -> (Vec<Commit>, bool) {
    let commits = value
        .get("commits")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|c| {
                    Some(Commit {
                        sha: c.get("sha")?.as_str()?.to_owned(),
                        subject: c.get("subject")?.as_str()?.to_owned(),
                        committed_at: c
                            .get("committedAt")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    (
        commits,
        value.get("truncated").and_then(Value::as_bool) == Some(true),
    )
}

/// A `VcsRef` as the comparison picker reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ref {
    pub name: String,
    pub remote_name: Option<String>,
}

impl Ref {
    pub fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            name: value.get("name")?.as_str()?.to_owned(),
            remote_name: value
                .get("remoteName")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    /// `remoteBranchName`: `origin/main` is `main`.
    fn branch(&self) -> &str {
        self.remote_name
            .as_deref()
            .and_then(|remote| self.name.strip_prefix(remote)?.strip_prefix('/'))
            .unwrap_or(&self.name)
    }
}

/// A branch the diff can compare against (`BaseRefChoice`).
#[derive(Clone, Debug, PartialEq)]
pub struct RefChoice {
    pub id: String,
    pub label: String,
    pub local: Option<Ref>,
    pub remote: Option<Ref>,
}

/// `buildBaseRefChoices`: each local branch with its remote (origin first), then remotes alone.
pub fn ref_choices(local: &[Ref], remote: &[Ref]) -> Vec<RefChoice> {
    let mut unused: Vec<bool> = vec![true; remote.len()];
    let mut choices: Vec<RefChoice> = local
        .iter()
        .map(|local| {
            let matches: Vec<usize> = (0..remote.len())
                .filter(|&i| unused[i] && remote[i].branch() == local.name)
                .collect();
            let pick = matches
                .iter()
                .copied()
                .find(|&i| remote[i].remote_name.as_deref() == Some("origin"))
                .or_else(|| matches.first().copied());
            if let Some(i) = pick {
                unused[i] = false;
            }
            RefChoice {
                id: format!("local:{}", local.name),
                label: local.name.clone(),
                local: Some(local.clone()),
                remote: pick.map(|i| remote[i].clone()),
            }
        })
        .collect();
    choices.extend(remote.iter().enumerate().filter(|(i, _)| unused[*i]).map(|(_, r)| {
        RefChoice {
            id: format!("remote:{}", r.name),
            label: r.name.clone(),
            local: None,
            remote: Some(r.clone()),
        }
    }));
    choices
}

/// `filterBaseRefChoices`.
pub fn filter_choices<'a>(choices: &'a [RefChoice], query: &str) -> Vec<&'a RefChoice> {
    let query = query.trim().to_lowercase();
    choices
        .iter()
        .filter(|choice| {
            query.is_empty()
                || choice.label.to_lowercase().contains(&query)
                || choice
                    .local
                    .as_ref()
                    .is_some_and(|r| r.name.to_lowercase().contains(&query))
                || choice
                    .remote
                    .as_ref()
                    .is_some_and(|r| r.name.to_lowercase().contains(&query))
        })
        .collect()
}

/// `MOCK_PREFIX`: `Mock`, `Fixtures`, `stub`… then a separator, a capital or the end.
fn mock_prefix(name: &str) -> bool {
    let boundary = |rest: &str| {
        rest.chars()
            .next()
            .is_none_or(|c| matches!(c, '-' | '_' | '.') || c.is_ascii_uppercase())
    };
    ["mock", "fixture", "stub", "fake"].iter().any(|word| {
        let mut chars = name.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if first.to_ascii_lowercase() != word.chars().next().unwrap_or(' ') {
            return false;
        }
        let Some(after) = chars.as_str().strip_prefix(&word[1..]) else {
            return false;
        };
        boundary(after) || after.strip_prefix('s').is_some_and(boundary)
    })
}

/// `isTestChangedFile`: tests and their mocks, fixtures and snapshots, by their path.
pub fn is_test_file(path: &str) -> bool {
    let mut segments: Vec<&str> = path.split('/').collect();
    let name = segments.pop().unwrap_or("");
    let dirs: Vec<String> = segments.iter().map(|s| s.to_lowercase()).collect();
    let lower = name.to_lowercase();
    let in_dir = |set: &[&str]| dirs.iter().any(|d| set.contains(&d.as_str()));
    let generated_files = [
        "bun.lock", "bun.lockb", "cargo.lock", "composer.lock", "deno.lock", "flake.lock",
        "gemfile.lock", "go.sum", "gradle.lockfile", "mix.lock", "npm-shrinkwrap.json",
        "package-lock.json", "packages.lock.json", "pipfile.lock", "pnpm-lock.yaml",
        "podfile.lock", "poetry.lock", "pubspec.lock", "uv.lock", "yarn.lock",
    ];
    let generated = generated_files.contains(&lower.as_str())
        || [".generated.", ".gen."].iter().any(|m| lower.contains(m))
        || [".g.dart", ".pb.go", ".pb.cc", ".pb.h", ".min.js", ".min.css", ".js.map", ".css.map"]
            .iter()
            .any(|e| lower.ends_with(e))
        || lower.ends_with("_pb2.py")
        || lower.ends_with("_pb2_grpc.py")
        || in_dir(&["__generated__", "_generated", "generated"]);
    if generated {
        return false;
    }
    // `name.ext` with a dotted second-to-last part, as `x.test.ts`.
    let inner = |words: &[&str]| {
        let parts: Vec<&str> = lower.split('.').collect();
        parts.len() >= 3 && words.contains(&parts[parts.len() - 2])
    };
    let mock_prefix = mock_prefix(name);
    if lower.ends_with(".snap")
        || inner(&["mock", "mocks", "fixture", "fixtures", "stub", "stubs", "fake", "fakes"])
        || mock_prefix
        || in_dir(&["__fixtures__", "__mocks__", "__snapshots__", "fakes", "fixture", "fixtures", "mock", "mocks", "stubs", "testdata"])
    {
        return true;
    }
    let stem_suffix = lower.rsplit_once('.').map(|(stem, _)| stem).unwrap_or("");
    let class_test = ["java", "kt", "kts", "scala", "groovy", "cs", "php", "swift", "m"]
        .iter()
        .any(|ext| {
            name.strip_suffix(&format!(".{ext}")).is_some_and(|stem| {
                stem.ends_with("Test") || stem.ends_with("Tests") || stem.ends_with("Spec")
            })
        });
    inner(&["test", "spec", "e2e", "eval", "stories"])
        || ["_test", "_tests", "_spec"].iter().any(|s| stem_suffix.ends_with(s))
        || (lower.starts_with("test_") && lower.ends_with(".py"))
        || lower == "conftest.py"
        || ((lower.starts_with("vitest.setup.") || lower.starts_with("jest.setup.")) && lower.split('.').count() == 3)
        || class_test
        || in_dir(&["__tests__", "__test__", "cypress", "e2e", "evals", "spec", "specs", "test", "tests"])
}

/// Splits a multi-file unified diff into per-file hunks, keyed by the new path.
fn split_patches(diff: &str) -> Vec<(String, String)> {
    let mut patches: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, String)> = None;
    let mut in_hunks = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(done) = current.take() {
                patches.push(done);
            }
            let path = rest
                .rsplit_once(" b/")
                .map(|(_, b)| b.to_owned())
                .unwrap_or_else(|| rest.to_owned());
            current = Some((path, String::new()));
            in_hunks = false;
            continue;
        }
        let Some((path, body)) = current.as_mut() else {
            continue;
        };
        if let Some(new_path) = line.strip_prefix("+++ b/") {
            *path = new_path.to_owned();
            continue;
        }
        if line.starts_with("@@") {
            in_hunks = true;
        }
        if in_hunks {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some(done) = current {
        patches.push(done);
    }
    patches
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sections() -> Vec<TurnSection> {
        turn_sections(
            &serde_json::json!({
                "diff": "diff --git a/README.md b/README.md\n",
                "repositories": [
                    {"name": "api", "repositoryPath": "/work/api", "relativePath": "api", "diff": "diff api\n"},
                    {"name": "empty", "repositoryPath": "/work/empty", "relativePath": "empty", "diff": ""},
                    {"name": "api-client", "repositoryPath": "/work/api/client", "relativePath": "api/client", "diff": "diff client\n"},
                    {"name": "shared", "repositoryPath": "/shared", "relativePath": "../shared", "diff": "diff s\n"},
                ],
            }),
            "wrapper",
        )
    }

    #[test]
    fn turn_sections_put_the_thread_folder_first_and_drop_empty_patches() {
        let rows: Vec<(String, String, String)> =
            sections().into_iter().map(|s| (s.key, s.name, s.relative_path)).collect();
        let expected = [(".", "wrapper", ""), ("/work/api", "api", "api"), ("/work/api/client", "api-client", "api/client"), ("/shared", "shared", "../shared")];
        assert_eq!(rows, expected.map(|(a, b, c)| (a.to_owned(), b.to_owned(), c.to_owned())));
        assert!(turn_sections(&serde_json::json!({"diff": ""}), "wrapper").is_empty());
        assert!(turn_sections(&serde_json::json!({"diff": "", "repositories": []}), "wrapper").is_empty());
    }

    #[test]
    fn a_thread_relative_path_maps_to_the_innermost_repository() {
        assert_eq!(repository_file_path("api/client", "src/a.ts"), "api/client/src/a.ts");
        assert_eq!(repository_file_path("", "src/a.ts"), "src/a.ts");
        let sections = sections();
        let (section, path) = section_for_path(&sections, "api/client/src/a.ts").unwrap();
        assert_eq!((section.name.as_str(), path.as_str()), ("api-client", "src/a.ts"));
        assert_eq!(section_for_path(&sections, "../shared/x.ts").unwrap().1, "x.ts");
        assert!(section_for_path(&sections, "README.md").is_none());
        assert!(section_for_path(&sections, "apiary/x.ts").is_none());
    }

    #[test]
    fn section_files_are_named_from_the_thread_folder() {
        let api = TurnSection {
            key: "/w/api".into(),
            name: "api".into(),
            repository_path: Some("/w/api".into()),
            relative_path: "api".into(),
            diff: "diff --git a/src/x.ts b/src/x.ts\n--- a/src/x.ts\n+++ b/src/x.ts\n@@ -1 +1 @@\n-a\n+b\n".into(),
        };
        let preview = DiffPreview::from_sections(&[&api]);
        assert_eq!(preview.files[0].path, "api/src/x.ts");
        assert_eq!(preview.patches[0].0, "api/src/x.ts");
        assert!(!preview.truncated);
    }

    #[test]
    fn git_repositories_are_the_changed_ones_then_the_rest_reached() {
        let repo = |path: &str, name: &str, cwd: &str| GitRepository { repository_path: path.into(), name: name.into(), cwd: cwd.into() };
        let changed = vec![repo("/work/web", "web", "/work/web")];
        let folders = serde_json::json!([
            {"path": "/work", "name": "work", "state": "git"},
            {"path": "/work/api", "name": "api", "state": "git"},
            {"path": "/work/web", "name": "web", "state": "git"},
            {"path": "/work/notes", "name": "notes", "state": "plain"},
        ]);
        let reached = reached_repositories(None, Some(&folders), Some("/work"));
        assert_eq!(git_repositories(changed.clone(), reached), [changed[0].clone(), repo("/work/api", "api", "/work/api")]);
        // A worktree thread reads its own checkouts, never the shared ones.
        let task = serde_json::json!({"repositories": [{"repositoryPath": "/work/api", "worktreePath": "/wt/api", "name": "api"}]});
        let reached = reached_repositories(Some(&task), Some(&folders), Some("/wt"));
        assert_eq!(git_repositories(vec![repo("/work/api", "api", "/work/api")], reached), [repo("/work/api", "api", "/wt/api")]);
        assert_eq!(git_repositories(changed.clone(), Vec::new()), changed);
    }
    use serde_json::json;

    const DIFF: &str = "diff --git a/src/a.ts b/src/a.ts\nindex 1..2 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\ndiff --git a/README.md b/README.md\nnew file mode 100644\n--- /dev/null\n+++ b/README.md\n@@ -0,0 +1 @@\n+# demo\n";

    #[test]
    fn reads_a_pull_request_patch_into_files() {
        let preview = DiffPreview::from_patch(DIFF, false);
        assert_eq!(preview.files.len(), 2);
        assert_eq!((preview.files[0].additions, preview.files[0].deletions), (1, 1));
        assert_eq!(preview.files[1].change, Change::Added);
        assert_eq!(preview.totals(), (2, 1));
    }

    #[test]
    fn parses_branch_range_and_flattens_expanded_files() {
        let preview = DiffPreview::parse(&json!({"sources": [
            {"kind": "working-tree", "diff": "", "files": []},
            {"kind": "branch-range", "baseRef": null, "diff": DIFF, "truncated": false, "files": [
                {"path": "src/a.ts", "previousPath": null, "additions": 1, "deletions": 1},
                {"path": "README.md", "previousPath": null, "additions": 1, "deletions": 0},
            ]},
        ]}))
        .unwrap();
        assert_eq!(preview.totals(), (2, 1));
        let mut expanded = HashSet::new();
        assert_eq!(preview.lines(&expanded).len(), 2);
        expanded.insert("src/a.ts".to_owned());
        let lines = preview.lines(&expanded);
        assert_eq!(
            lines[1..5],
            [
                DiffLine::Hunk("@@ -1,2 +1,2 @@".into()),
                DiffLine::Context("keep".into()),
                DiffLine::Removed("old".into()),
                DiffLine::Added("new".into()),
            ]
        );
        assert!(matches!(
            lines[5],
            DiffLine::File {
                index: 1,
                expanded: false
            }
        ));
    }

    #[test]
    fn split_rows_pair_removals_with_the_additions_after_them() {
        let unified = [
            DiffLine::Hunk("@@".into()),
            DiffLine::Context("keep".into()),
            DiffLine::Removed("a".into()),
            DiffLine::Removed("b".into()),
            DiffLine::Added("c".into()),
            DiffLine::Added("d".into()),
            DiffLine::Added("e".into()),
        ];
        let rows = pair_lines(&unified);
        assert_eq!(rows.len(), 5);
        assert_eq!(
            rows[2],
            DiffLine::Pair {
                old: Some("a".into()),
                new: Some("c".into()),
                context: false
            }
        );
        assert_eq!(
            rows[4],
            DiffLine::Pair {
                old: None,
                new: Some("e".into()),
                context: false
            }
        );
    }

    #[test]
    fn lazy_files_show_their_headers_until_their_patches_land() {
        let mut preview = DiffPreview::from_patch(DIFF, false);
        preview.source.deferred = true;
        assert!(preview.lazy());
        let expanded: HashSet<String> = ["src/a.ts".to_owned(), "README.md".to_owned()].into();
        let mut loaded = HashMap::new();
        loaded.insert("src/a.ts".to_owned(), FilePatch::Loading);
        loaded.insert(
            "README.md".to_owned(),
            FilePatch::Ready {
                patch: "@@ -0,0 +1 @@\n+# demo\n".into(),
                truncated: false,
            },
        );
        let lines = preview.lines_with(&expanded, Some(&loaded));
        assert_eq!(
            lines,
            [
                DiffLine::File {
                    index: 0,
                    expanded: false
                },
                DiffLine::File {
                    index: 1,
                    expanded: true
                },
                DiffLine::Hunk("@@ -0,0 +1 @@".into()),
                DiffLine::Added("# demo".into()),
            ]
        );
    }

    #[test]
    fn test_files_follow_changed_file_kind() {
        for path in ["src/a.test.ts", "src/__tests__/b.ts", "x_test.go", "FooTest.java", "test_x.py", "__snapshots__/a.snap", "MockClock.ts", "a.fixtures.json", "conftest.py"] {
            assert!(is_test_file(path), "{path}");
        }
        for path in ["src/a.ts", "Latest.java", "Mockup.ts", "pnpm-lock.yaml", "README.md"] {
            assert!(!is_test_file(path), "{path}");
        }
    }

    #[test]
    fn turns_read_newest_first() {
        let turns = turn_summaries(&[
            json!({"runId": "r1", "appRunOrdinal": 1, "capturedAt": "2026-11-30T08:00:00Z"}),
            json!({"runId": "r2", "appRunOrdinal": 2, "capturedAt": "2026-11-30T09:00:00Z"}),
            json!({"runId": null, "appRunOrdinal": null}),
        ]);
        assert_eq!(turns.iter().map(|t| t.turn_count).collect::<Vec<_>>(), [2, 1]);
    }

    #[test]
    fn base_refs_pair_local_branches_with_their_remote() {
        let r = |name: &str, remote: Option<&str>| Ref {
            name: name.into(),
            remote_name: remote.map(str::to_owned),
        };
        let choices = ref_choices(
            &[r("main", None), r("feature", None)],
            &[
                r("upstream/main", Some("upstream")),
                r("origin/main", Some("origin")),
                r("origin/release", Some("origin")),
            ],
        );
        assert_eq!(choices.len(), 4);
        assert_eq!(choices[0].remote.as_ref().unwrap().name, "origin/main");
        assert!(choices[1].remote.is_none());
        assert_eq!(choices[2].label, "upstream/main");
        assert_eq!(filter_choices(&choices, "REL").len(), 1);
        let mut files = vec![
            FileStat { path: "b10.ts".into(), additions: 0, deletions: 0, change: Change::Modified },
            FileStat { path: "B2.ts".into(), additions: 0, deletions: 0, change: Change::Modified },
            FileStat { path: "a.ts".into(), additions: 0, deletions: 0, change: Change::Modified },
        ];
        sort_files(&mut files);
        assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.ts", "B2.ts", "b10.ts"]);
        let mut numbered = vec![
            FileStat { path: "a.ts".into(), additions: 0, deletions: 0, change: Change::Modified },
            FileStat { path: "1.ts".into(), additions: 0, deletions: 0, change: Change::Modified },
        ];
        sort_files(&mut numbered);
        assert_eq!(numbered[0].path, "1.ts");
    }

    #[test]
    fn change_types_follow_the_contract() {
        assert_eq!(Change::parse(Some("new")), Change::Added);
        assert_eq!(Change::parse(Some("rename-pure")), Change::Renamed);
        assert_eq!(Change::parse(None), Change::Modified);
    }
}
