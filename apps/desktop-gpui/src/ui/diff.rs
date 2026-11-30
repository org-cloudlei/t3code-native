//! The right panel's Diff surface (`DiffPanel.tsx` in `DiffPanelShell` embedded mode): the
//! toolbar (scope with turns and commits, comparison target, totals, refresh, expand all,
//! stacked/split, wrap, whitespace, test files, file tree) over the selection's files, each a
//! 32px header that expands into its hunks. A large change lists its files first and reads their
//! patches four at a time (`useReviewFilePatches`), each header saying when its patch failed or
//! is partial (`DiffFileStatus`). Virtualized so a large diff lays out only the visible lines.

use super::right_panel::{MenuState, dropdown};
use super::widgets::{Typography, lucide, tip};
use crate::model::diff::{
    Change, Commit, DiffLine, DiffPreview, FILE_BATCH, FilePatch, FileStat, Ref, RefChoice,
    Selection, TRUNCATED_MARKER, TurnSummary, filter_choices, is_test_file, pair_lines,
    parse_commits, ref_choices, sort_files, turn_summaries,
};
use crate::state::Stores;
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

/// `diffHeaderHeight`, and a code line at the default `--diffs-font-size`.
const HEADER_HEIGHT: f32 = 32.;
const LINE_HEIGHT: f32 = 20.;
const CODE_SIZE: f32 = 12.;
/// `@max-[20rem]/diff-refs`: below this the refs show as "vs" and the target alone.
const REFS_NARROW: f32 = 320.;
/// The toolbar's end group: totals, refresh, expand, the layout pair and three toggles.
const END_GROUP: f32 = 34. + 28. + 28. + 70. + 28. * 3. + 4. * 6.;
const TREE_WIDTH: f32 = 220.;
/// `patchReads`: patches read at once.
const PATCH_READS: usize = 4;
/// `listRefs`' `limit`.
const REF_LIMIT: usize = 100;
const REF_DEBOUNCE: Duration = Duration::from_millis(150);

/// Expands or collapses a file by its path.
pub(crate) type Toggle = Rc<dyn Fn(&str, &mut App)>;

/// A lazily read file's state in its header (`DiffFileStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileStatus {
    Failed,
    Partial,
}

/// The scope menu's submenus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Submenu {
    Turns,
    Commits,
}

/// What the panel reads for its context, from the route.
#[derive(Clone, Debug, PartialEq)]
struct Context_ {
    key: String,
    cwd: Option<String>,
    thread_id: Option<String>,
    project_name: String,
}

pub struct DiffView {
    stores: Stores,
    context: Option<Context_>,
    /// `diffPanelStore`: each thread's selection, and the comparison target it remembers.
    selections: HashMap<String, Selection>,
    bases: HashMap<String, Option<String>>,
    preview: Option<Rc<DiffPreview>>,
    loading: bool,
    error: Option<String>,
    request: u64,
    /// The selection the preview answers, so a newer one replaces it.
    loaded: Option<(String, Selection, bool)>,
    patches: HashMap<String, FilePatch>,
    queue: VecDeque<String>,
    in_flight: usize,
    /// Per scope (`collapseScopeKey`), the files whose state differs from the default.
    flipped: HashMap<String, HashSet<String>>,
    /// The folder's VCS status last seen; a change reads the git scopes again.
    status: Option<Value>,
    /// The diff changed while the tab was hidden; showing it reads again.
    stale: bool,
    /// `useDiffPanelSessionStore().ignoreWhitespace`, seeded by `diffIgnoreWhitespace`.
    ignore_whitespace: Option<bool>,
    hide_tests: bool,
    lines: Rc<Vec<DiffLine>>,
    list: ListState,
    /// `wordWrapOverride ?? settings.wordWrap`.
    wrap: Option<bool>,
    tree_open: bool,
    scope_menu: MenuState,
    submenu: Option<Submenu>,
    /// The pointer is over the open submenu, so a press there is not outside the menu.
    in_submenu: Rc<std::cell::Cell<bool>>,
    base_menu: MenuState,
    commits: Option<Result<(Vec<Commit>, bool), String>>,
    refs: Option<(Vec<Ref>, Vec<Ref>)>,
    ref_query: Option<(Entity<InputState>, Subscription)>,
    ref_task: Option<Task<()>>,
    /// The thread and checkpoint count the turns were last read from.
    checkpoints_seen: (Option<String>, usize),
    _subscriptions: Vec<Subscription>,
}

impl DiffView {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![
            cx.observe(&stores.prefs, |this, _, cx| this.rebuild(cx)),
            cx.observe(&stores.nav, |this, _, cx| this.sync(cx)),
            cx.observe(&stores.shell, |this, _, cx| this.sync(cx)),
            cx.observe(&stores.layout, |this, _, cx| this.sync(cx)),
            cx.observe(&stores.streams, |this, _, cx| this.sync(cx)),
            // Only a new checkpoint changes the turns; streamed text leaves the panel alone.
            cx.observe(&stores.thread, |this, store, cx| {
                let store = store.read(cx);
                let seen = (store.thread_id.clone(), store.detail.entities.checkpoints.len());
                if this.checkpoints_seen != seen {
                    this.checkpoints_seen = seen;
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            stores,
            context: None,
            selections: HashMap::new(),
            bases: HashMap::new(),
            preview: None,
            loading: false,
            error: None,
            request: 0,
            loaded: None,
            patches: HashMap::new(),
            queue: VecDeque::new(),
            in_flight: 0,
            flipped: HashMap::new(),
            status: None,
            stale: false,
            ignore_whitespace: None,
            hide_tests: false,
            lines: Rc::default(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            wrap: None,
            tree_open: false,
            scope_menu: MenuState::default(),
            submenu: None,
            in_submenu: Rc::default(),
            base_menu: MenuState::default(),
            commits: None,
            refs: None,
            ref_query: None,
            ref_task: None,
            checkpoints_seen: (None, 0),
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    fn client_bool(&self, key: &str, default: bool, cx: &App) -> bool {
        super::settings::client_value(&self.stores.prefs.read(cx).prefs, key)
            .as_bool()
            .unwrap_or(default)
    }

    fn split(&self, cx: &App) -> bool {
        super::settings::client_value(&self.stores.prefs.read(cx).prefs, "diffLayout")
            == json!("split")
    }

    fn wrap(&self, cx: &App) -> bool {
        self.wrap
            .unwrap_or_else(|| self.client_bool("wordWrap", true, cx))
    }

    fn ignore_whitespace(&self, cx: &App) -> bool {
        self.ignore_whitespace
            .unwrap_or_else(|| self.client_bool("diffIgnoreWhitespace", true, cx))
    }

    fn selection(&self) -> Selection {
        self.context
            .as_ref()
            .and_then(|c| self.selections.get(&c.key))
            .cloned()
            .unwrap_or_default()
    }

    /// The thread's completed turns, newest first.
    fn turns(&self, cx: &App) -> Vec<TurnSummary> {
        let Some(thread_id) = self.context.as_ref().and_then(|c| c.thread_id.clone()) else {
            return Vec::new();
        };
        let store = self.stores.thread.read(cx);
        if store.thread_id.as_deref() != Some(thread_id.as_str()) {
            return Vec::new();
        }
        turn_summaries(&store.detail.entities.checkpoints)
    }

    fn is_repo(&self, cx: &App) -> bool {
        self.stores
            .streams
            .read(cx)
            .items
            .get("vcs-status")
            .and_then(|item| item.pointer("/local/isRepo"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    fn visible(&self, cx: &App) -> bool {
        self.context
            .as_ref()
            .is_some_and(|c| self.stores.layout.read(cx).diff_visible(&c.key))
    }

    /// Follows the route's thread and folder; a change in either, or in the folder's VCS
    /// status, reads the selection again.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let resolved = super::right_panel::surfaces::SurfaceContext::resolve(&self.stores, cx);
        let context = Context_ {
            key: resolved.panel_key,
            cwd: resolved.cwd,
            thread_id: resolved.thread_id,
            project_name: resolved.project_name,
        };
        let status = self
            .stores
            .streams
            .read(cx)
            .items
            .get("vcs-status")
            .and_then(|item| item.get("local").cloned());
        let moved = self.context.as_ref() != Some(&context);
        let changed = status.is_some() && self.status.is_some() && status != self.status;
        if status.is_some() {
            self.status = status;
        }
        if moved {
            self.context = Some(context);
            self.preview = None;
            self.loaded = None;
            self.patches.clear();
            self.queue.clear();
            self.commits = None;
            self.refs = None;
            self.stale = true;
        } else if changed && self.selection().is_git() {
            self.stale = true;
        }
        // The web reads again when the panel shows (`refreshOnShow`), and on each mutation.
        if self.stale && self.visible(cx) {
            self.stale = false;
            self.fetch(cx);
        }
        if moved {
            self.rebuild(cx);
        }
    }

    fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        let Some(key) = self.context.as_ref().map(|c| c.key.clone()) else {
            return;
        };
        if let Some(base) = match &selection {
            Selection::Branch { base } | Selection::Commit { base, .. } => Some(base.clone()),
            _ => None,
        } {
            self.bases.insert(key.clone(), base);
        }
        self.selections.insert(key, selection);
        self.scope_menu.dismiss();
        self.submenu = None;
        self.base_menu.dismiss();
        self.fetch(cx);
    }

    /// `selectGitScope`: "Changes" keeps the comparison target it had.
    fn select_scope(&mut self, unstaged: bool, cx: &mut Context<Self>) {
        let key = self.context.as_ref().map(|c| c.key.clone()).unwrap_or_default();
        let selection = if unstaged {
            Selection::Unstaged
        } else {
            Selection::Branch {
                base: self.bases.get(&key).cloned().flatten(),
            }
        };
        self.select(selection, cx);
    }

    /// The section the collapse state and scroll belong to (`reviewSectionId`).
    fn scope_key(&self) -> String {
        let key = self.context.as_ref().map(|c| c.key.as_str()).unwrap_or("");
        let section = match self.selection() {
            Selection::Branch { .. } => "branch".to_owned(),
            Selection::Unstaged => "unstaged".to_owned(),
            Selection::Commit { sha, .. } => format!("commit:{sha}"),
            Selection::Turn { run_id } => format!("turn:{run_id}"),
        };
        format!("{key}:{section}")
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let Some(context) = self.context.clone() else {
            return;
        };
        let selection = self.selection();
        let ignore = self.ignore_whitespace(cx);
        self.request += 1;
        let request = self.request;
        self.loading = true;
        self.error = None;
        let reply = match &selection {
            Selection::Turn { run_id } => {
                let turns = self.turns(cx);
                let (Some(thread_id), Some(turn)) = (
                    context.thread_id.clone(),
                    turns
                        .iter()
                        .find(|t| t.run_id == *run_id)
                        .or_else(|| turns.first()),
                ) else {
                    self.loading = false;
                    self.preview = None;
                    cx.notify();
                    return;
                };
                self.stores.client.call_with_reply(
                    "orchestration.getTurnDiff",
                    json!({
                        "threadId": thread_id,
                        "fromTurnCount": turn.turn_count.saturating_sub(1),
                        "toTurnCount": turn.turn_count,
                        "ignoreWhitespace": ignore,
                    }),
                )
            }
            git => {
                let Some(cwd) = context.cwd.clone() else {
                    self.loading = false;
                    cx.notify();
                    return;
                };
                let mut input = json!({
                    "cwd": cwd,
                    "ignoreWhitespace": ignore,
                    "metadataOnly": true,
                });
                if let Some(base) = git.base() {
                    input["baseRef"] = json!(base);
                }
                match git {
                    Selection::Commit { sha, .. } => input["commitSha"] = json!(sha),
                    Selection::Unstaged => input["sourceKind"] = json!("working-tree"),
                    _ => input["sourceKind"] = json!("branch-range"),
                }
                self.stores
                    .client
                    .call_with_reply("review.getDiffPreview", input)
            }
        };
        let key = context.key.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                // Only the newest read lands; an older one would undo a toggle.
                if this.request != request {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(Ok(value)) => this.land(&key, &selection, ignore, &value, cx),
                    Ok(Err(error)) => this.error = Some(rpc_message(&error)),
                    Err(_) => {}
                }
                this.rebuild(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn land(
        &mut self,
        key: &str,
        selection: &Selection,
        ignore: bool,
        value: &Value,
        cx: &mut Context<Self>,
    ) {
        let preview = match selection {
            Selection::Turn { .. } => {
                // `turnDiffSections`: the folder's own patch, then each tracked repository's.
                let mut diff = value
                    .get("diff")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                for repository in value
                    .get("repositories")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(patch) = repository.get("diff").and_then(Value::as_str) {
                        if !diff.is_empty() {
                            diff.push('\n');
                        }
                        diff.push_str(patch);
                    }
                }
                let truncated = diff.ends_with(TRUNCATED_MARKER);
                let diff = diff.trim_end_matches(TRUNCATED_MARKER);
                DiffPreview::from_patch(diff, truncated)
            }
            git => {
                let kind = match git {
                    Selection::Unstaged => "working-tree",
                    Selection::Commit { .. } => "commit",
                    _ => "branch-range",
                };
                let Some(mut preview) = DiffPreview::parse_kind(value, kind) else {
                    self.preview = None;
                    return;
                };
                if preview.lazy() {
                    sort_files(&mut preview.files);
                }
                preview
            }
        };
        let same = self
            .loaded
            .as_ref()
            .is_some_and(|(k, s, i)| k == key && s == selection && *i == ignore);
        self.loaded = Some((key.to_owned(), selection.clone(), ignore));
        let lazy = preview.lazy();
        self.preview = Some(Rc::new(preview));
        // A refreshed comparison reads its loaded patches again; a new one starts over.
        let wanted: Vec<String> = if same {
            self.patches.keys().cloned().collect()
        } else {
            Vec::new()
        };
        self.patches.clear();
        self.queue.clear();
        if lazy {
            let files: Vec<String> = self
                .preview
                .as_ref()
                .map(|p| p.files.iter().map(|f| f.path.clone()).collect())
                .unwrap_or_default();
            for path in files.iter().take(FILE_BATCH).chain(wanted.iter()) {
                self.want(path);
            }
            self.pump(cx);
        }
    }

    /// `requestFile`: queues a file's patch.
    fn want(&mut self, path: &str) {
        if self.patches.contains_key(path) || self.queue.iter().any(|p| p == path) {
            return;
        }
        self.patches.insert(path.to_owned(), FilePatch::Loading);
        self.queue.push_back(path.to_owned());
    }

    /// `loadNextFiles`: the next batch after the files already read.
    fn load_next(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.clone() else {
            return;
        };
        let pending: Vec<String> = preview
            .files
            .iter()
            .filter(|f| !self.patches.contains_key(&f.path))
            .take(FILE_BATCH)
            .map(|f| f.path.clone())
            .collect();
        for path in pending {
            self.want(&path);
        }
        self.pump(cx);
    }

    /// Starts queued patch reads, `PATCH_READS` at a time.
    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.in_flight < PATCH_READS {
            let Some(path) = self.queue.pop_front() else {
                break;
            };
            self.read_patch(path, cx);
        }
    }

    fn read_patch(&mut self, path: String, cx: &mut Context<Self>) {
        let (Some(preview), Some(context)) = (self.preview.clone(), self.context.clone()) else {
            return;
        };
        let Some(cwd) = preview.source.cwd.clone().or(context.cwd) else {
            return;
        };
        let selection = self.selection();
        let (previous, change) = preview
            .source
            .previous
            .get(&path)
            .cloned()
            .unwrap_or_default();
        let kind = preview.source.kind.clone();
        let mut file = json!({"path": path, "previousPath": previous, "sourceKind": kind});
        if let Some(change) = change {
            file["changeType"] = json!(change);
        }
        let mut input = json!({
            "cwd": cwd,
            "ignoreWhitespace": self.ignore_whitespace(cx),
            "file": file,
        });
        let base = match &selection {
            Selection::Commit { base, .. } => base.clone(),
            _ => preview.base_ref.clone().or(selection.base().map(str::to_owned)),
        };
        if let Some(base) = base {
            input["baseRef"] = json!(base);
        }
        if kind == "commit" {
            input["commitSha"] = json!(preview.source.id);
        }
        if let Some(merge_base) = &preview.source.merge_base {
            input["mergeBase"] = json!(merge_base);
        }
        self.in_flight += 1;
        let reply = self
            .stores
            .client
            .call_with_reply("review.getDiffPreview", input);
        let request = self.request;
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.in_flight = this.in_flight.saturating_sub(1);
                if this.request == request {
                    let patch = match result {
                        Ok(Ok(value)) => match DiffPreview::parse_kind(&value, &kind) {
                            Some(source) if source.source.kind == kind => {
                                match source.patches.into_iter().find(|(p, _)| *p == path) {
                                    Some((_, patch)) => FilePatch::Ready {
                                        patch,
                                        truncated: source.truncated,
                                    },
                                    None if source.files.iter().any(|f| f.path == path) => {
                                        FilePatch::Ready {
                                            patch: String::new(),
                                            truncated: source.truncated,
                                        }
                                    }
                                    None => FilePatch::Failed,
                                }
                            }
                            _ => FilePatch::Failed,
                        },
                        _ => FilePatch::Failed,
                    };
                    this.patches.insert(path.clone(), patch);
                    this.rebuild(cx);
                }
                this.pump(cx);
            });
        })
        .detach();
    }

    /// `retry`: reads a failed file's patch again.
    fn retry(&mut self, path: &str, cx: &mut Context<Self>) {
        self.patches.remove(path);
        self.want(path);
        self.pump(cx);
        self.rebuild(cx);
    }

    /// `diffFilesCollapsed` seeds each scope; the scope remembers what was toggled.
    fn collapsed_by_default(&self, cx: &App) -> bool {
        self.client_bool("diffFilesCollapsed", true, cx)
    }

    fn expanded(&self, cx: &App) -> HashSet<String> {
        let Some(preview) = &self.preview else {
            return HashSet::new();
        };
        let default = self.collapsed_by_default(cx);
        let flipped = self.flipped.get(&self.scope_key());
        preview
            .files
            .iter()
            .filter(|f| default == flipped.is_some_and(|set| set.contains(&f.path)))
            .map(|f| f.path.clone())
            .collect()
    }

    /// `toggleDiffFileCollapsed`: a lazy file not read yet is asked for as it opens.
    fn toggle_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let lazy = self.preview.as_ref().is_some_and(|p| p.lazy());
        let pending = lazy && !matches!(self.patches.get(path), Some(FilePatch::Ready { .. }));
        if lazy {
            self.want(path);
            self.pump(cx);
        }
        let expanded = self.expanded(cx).contains(path);
        // A pending file opens rather than closes (`pending || next.has(fileKey)`).
        let open = pending || !expanded;
        let default_open = !self.collapsed_by_default(cx);
        let scope = self.scope_key();
        let flipped = self.flipped.entry(scope).or_default();
        if open == default_open {
            flipped.remove(path);
        } else {
            flipped.insert(path.to_owned());
        }
        self.rebuild(cx);
    }

    /// `toggleAllDiffFiles`: everything open while all are collapsed, else everything closed.
    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.clone() else {
            return;
        };
        let shown: Vec<String> = self
            .shown_files()
            .into_iter()
            .map(|i| preview.files[i].path.clone())
            .collect();
        let expanded = self.expanded(cx);
        let all_collapsed = shown.iter().all(|p| !expanded.contains(p));
        let default_open = !self.collapsed_by_default(cx);
        let scope = self.scope_key();
        let flipped = self.flipped.entry(scope).or_default();
        for path in &shown {
            if all_collapsed == default_open {
                flipped.remove(path);
            } else {
                flipped.insert(path.clone());
            }
        }
        if all_collapsed && preview.lazy() {
            for path in &shown {
                self.want(path);
            }
            self.pump(cx);
        }
        self.rebuild(cx);
    }

    /// The files the list shows, test files left out while they are hidden.
    fn shown_files(&self) -> Vec<usize> {
        let Some(preview) = &self.preview else {
            return Vec::new();
        };
        preview
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| !self.hide_tests || !is_test_file(&f.path))
            .map(|(i, _)| i)
            .collect()
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let expanded = self.expanded(cx);
        let unified = match &self.preview {
            Some(preview) => {
                let lines = if preview.lazy() {
                    preview.lines_with(&expanded, Some(&self.patches))
                } else {
                    preview.lines(&expanded)
                };
                if self.hide_tests {
                    // Hiding is display-only; the file indexes stay those of the full list.
                    let shown: HashSet<usize> = self.shown_files().into_iter().collect();
                    let mut keep = true;
                    lines
                        .into_iter()
                        .filter(|line| {
                            if let DiffLine::File { index, .. } = line {
                                keep = shown.contains(index);
                            }
                            keep
                        })
                        .collect()
                } else {
                    lines
                }
            }
            None => Vec::new(),
        };
        let lines = if self.split(cx) {
            pair_lines(&unified)
        } else {
            unified
        };
        if *self.lines != lines {
            self.lines = Rc::new(lines);
            self.list.reset(self.lines.len() + 1);
        }
        cx.notify();
    }

    fn set_layout(&mut self, split: bool, cx: &mut Context<Self>) {
        let value = if split { "split" } else { "stacked" };
        self.stores.prefs.update(cx, |prefs, cx| {
            prefs.update(
                |p| {
                    p.client.insert("diffLayout".into(), json!(value));
                },
                cx,
            )
        });
    }

    /// The branch's commits for the Commits submenu (`review.getBranchCommits`).
    fn load_commits(&mut self, cx: &mut Context<Self>) {
        let Some(cwd) = self.context.as_ref().and_then(|c| c.cwd.clone()) else {
            return;
        };
        let key = self.context.as_ref().map(|c| c.key.clone()).unwrap_or_default();
        let mut input = json!({"cwd": cwd});
        if let Some(base) = self.bases.get(&key).cloned().flatten() {
            input["baseRef"] = json!(base);
        }
        let reply = self
            .stores
            .client
            .call_with_reply("review.getBranchCommits", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.commits = Some(match result {
                    Ok(Ok(value)) => Ok(parse_commits(&value)),
                    Ok(Err(error)) => Err(rpc_message(&error)),
                    Err(_) => return,
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// `vcs.listRefs` for the comparison picker, local and remote, filtered by its search.
    fn load_refs(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(cwd) = self
            .preview
            .as_ref()
            .and_then(|p| p.source.cwd.clone())
            .or_else(|| self.context.as_ref().and_then(|c| c.cwd.clone()))
        else {
            return;
        };
        let client = self.stores.client.clone();
        let input = |kind: &str| {
            let mut input = json!({
                "cwd": cwd,
                "includeMatchingRemoteRefs": true,
                "refKind": kind,
                "limit": REF_LIMIT,
            });
            if !query.trim().is_empty() {
                input["query"] = json!(query.trim());
            }
            input
        };
        let (local, remote) = (input("local"), input("remote"));
        let debounce = self.refs.is_some();
        self.ref_task = Some(cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(REF_DEBOUNCE).await;
            }
            let local = client.call_with_reply("vcs.listRefs", local);
            let remote = client.call_with_reply("vcs.listRefs", remote);
            let parse = |result: Result<Result<Value, String>, _>| -> Vec<Ref> {
                result
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|v| {
                        v.get("refs")
                            .and_then(Value::as_array)
                            .map(|r| r.iter().filter_map(Ref::parse).collect())
                    })
                    .unwrap_or_default()
            };
            let local = parse(local.recv().await);
            let remote = parse(remote.recv().await);
            let _ = this.update(cx, |this, cx| {
                this.refs = Some((local, remote));
                cx.notify();
            });
        }));
    }

    fn ref_query(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.ref_query {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search refs..."));
        let subscription = cx.subscribe(&input, |this, state, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let query = state.read(cx).value().to_string();
                this.load_refs(query, cx);
            }
        });
        self.ref_query = Some((input.clone(), subscription));
        input
    }

    /// `DiffPanel`'s file header: expand chevron, change mark, path, copy, and the counts.
    /// One file's header; `toggle` expands or collapses it by path. The pull request panel's
    /// Code tab draws its files with this too.
    pub(crate) fn render_file(
        file: &FileStat,
        index: usize,
        expanded: bool,
        toggle: Toggle,
        cx: &mut App,
    ) -> AnyElement {
        Self::render_file_with(file, index, expanded, None, toggle, None, None, cx)
    }

    /// `render_file` with the lazily read file's status and its retry (`DiffFileHeaderSuffix`),
    /// and `open` for a click on the path (`getDiffHeaderClickAction`'s "open").
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_file_with(
        file: &FileStat,
        index: usize,
        expanded: bool,
        status: Option<FileStatus>,
        toggle: Toggle,
        retry: Option<Toggle>,
        open: Option<Toggle>,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let path = file.path.clone();
        let toggle_path = path.clone();
        let copy_path = path.clone();
        let (mark, mark_color) = match file.change {
            Change::Added => (Lucide::SquarePlus, extra.success_foreground),
            Change::Deleted => (Lucide::SquareMinus, extra.error_foreground),
            Change::Renamed => (Lucide::SquareArrowRight, extra.info_foreground),
            Change::Modified => (Lucide::SquareDot, extra.info_foreground),
        };
        let hover = theme.foreground.opacity(0.24);
        let accent = theme.accent;
        let counts = |value: u64, sign: &str, color: Hsla| {
            div()
                .min_w(px(30.))
                .text_right()
                .font_family(theme.mono_font_family.clone())
                .tw(11., 12.)
                .text_color(color)
                .child(format!("{sign}{value}"))
        };
        let status_button = status.map(|status| {
            let (icon, label) = match status {
                FileStatus::Failed => (Lucide::RotateCw, "Retry loading diff"),
                FileStatus::Partial => (
                    Lucide::Info,
                    "This file is too large to show in full. Counts include all changes.",
                ),
            };
            let muted = theme.muted_foreground;
            let fg = theme.foreground;
            let retry_path = path.clone();
            div()
                .id(("diff-file-status", index))
                .debug_selector(move || {
                    match status {
                        FileStatus::Failed => "Retry loading diff",
                        FileStatus::Partial => "Partial diff preview",
                    }
                    .into()
                })
                .size(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(muted)
                .hover(move |d| d.bg(accent).text_color(fg))
                .tooltip(tip(label))
                .child(lucide(icon).size(px(12.)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if let (FileStatus::Failed, Some(retry)) = (status, retry.as_ref()) {
                        retry(&retry_path, cx);
                    }
                })
        });
        h_flex()
            .id(("diff-file", index))
            .debug_selector(|| format!("diff-file-{index}"))
            .group(SharedString::from(format!("diff-file-{index}")))
            .w_full()
            .h(px(HEADER_HEIGHT))
            .border_l(px(3.))
            .border_color(transparent_black())
            .pl(px(5.))
            .pr_3()
            .gap_1()
            .bg(theme.background)
            .tw(12., 16.)
            .cursor_pointer()
            .hover(move |d| d.border_color(hover))
            .child(
                div()
                    .id(("diff-file-toggle", index))
                    .size(px(20.))
                    .ml(px(-2.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .hover(move |d| d.bg(accent))
                    .tooltip(tip(if expanded {
                        "Collapse diff"
                    } else {
                        "Expand diff"
                    }))
                    .child(
                        lucide(if expanded {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size(px(16.))
                        .text_color(theme.muted_foreground.opacity(0.8)),
                    ),
            )
            .child(
                lucide(mark)
                    .size(px(16.))
                    .ml_1()
                    .flex_none()
                    .text_color(mark_color),
            )
            .child({
                let open_path = path.clone();
                div()
                    .id(("diff-file-title", index))
                    .ml_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.foreground)
                    .child(file.path.clone())
                    .when_some(open, move |d, open| {
                        d.on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            open(&open_path, cx);
                        })
                    })
            })
            .child(
                div()
                    .id(("diff-copy-path", index))
                    .size(px(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .hover(move |d| d.bg(accent))
                    .tooltip(tip("Copy file path"))
                    .child(
                        lucide(Lucide::Copy)
                            .size(px(12.))
                            .text_color(theme.muted_foreground),
                    )
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                    }),
            )
            .children(status_button)
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(9.))
                    .child(counts(file.additions, "+", extra.success_foreground))
                    .child(counts(file.deletions, "-", extra.error_foreground)),
            )
            .on_click(move |_, _, cx| toggle(&toggle_path, cx))
            .into_any_element()
    }

    /// One display line; a file line's header reads its stats from `file`.
    pub(crate) fn render_line(
        line: &DiffLine,
        index: usize,
        wrap: bool,
        file: &dyn Fn(usize, &App) -> Option<FileStat>,
        toggle: Toggle,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let mono = theme.mono_font_family.clone();
        let added = extra.success_foreground.opacity(0.12);
        let removed = extra.error_foreground.opacity(0.12);
        let half = |text: Option<String>, bg: Option<Hsla>, fg: Hsla, marker: &'static str| {
            h_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .px_3()
                .gap_2()
                .when_some(bg, |d, bg| d.bg(bg))
                .text_color(fg)
                .child(
                    div()
                        .w(px(10.))
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(marker),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .map(|d| {
                            if wrap {
                                d
                            } else {
                                d.whitespace_nowrap().overflow_hidden()
                            }
                        })
                        .child(text.unwrap_or_default()),
                )
        };
        let row = |child: AnyElement| {
            h_flex()
                .w_full()
                .items_stretch()
                .font_family(mono.clone())
                .tw(CODE_SIZE, LINE_HEIGHT)
                .child(child)
                .into_any_element()
        };
        match line {
            DiffLine::File {
                index: file_index,
                expanded,
            } => match file(*file_index, cx) {
                Some(file) => Self::render_file(&file, index, *expanded, toggle, cx),
                None => div().into_any_element(),
            },
            DiffLine::Hunk(text) => h_flex()
                .w_full()
                .h(px(24.))
                .px_3()
                .bg(theme.background.blend(theme.foreground.opacity(0.03)))
                .tw(11., 16.)
                .text_color(theme.foreground.opacity(0.5))
                .child(div().truncate().child(text.clone()))
                .into_any_element(),
            DiffLine::Added(text) => {
                row(half(Some(text.clone()), Some(added), theme.foreground, "+").into_any_element())
            }
            DiffLine::Removed(text) => row(
                half(Some(text.clone()), Some(removed), theme.foreground, "-").into_any_element(),
            ),
            DiffLine::Context(text) => row(
                half(Some(text.clone()), None, theme.foreground.opacity(0.85), "")
                    .into_any_element(),
            ),
            DiffLine::Note(text) => div()
                .w_full()
                .px_3()
                .py(px(6.))
                .tw_2xs()
                .text_color(theme.muted_foreground)
                .child(text.clone())
                .into_any_element(),
            DiffLine::Pair { old, new, context } => {
                let (old_bg, new_bg, fg) = if *context {
                    (None, None, theme.foreground.opacity(0.85))
                } else {
                    (
                        old.as_ref().map(|_| removed),
                        new.as_ref().map(|_| added),
                        theme.foreground,
                    )
                };
                let old_marker = if *context || old.is_none() { "" } else { "-" };
                let new_marker = if *context || new.is_none() { "" } else { "+" };
                row(h_flex()
                    .w_full()
                    .items_stretch()
                    .child(half(old.clone(), old_bg, fg, old_marker))
                    .child(div().w(px(1.)).flex_none().bg(theme.border))
                    .child(half(new.clone(), new_bg, fg, new_marker))
                    .into_any_element())
            }
        }
    }

    /// `Button` xs: the scope menu's secondary trigger and the target's ghost-muted one.
    fn menu_trigger(
        id: &'static str,
        label: String,
        secondary: bool,
        open: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (accent, fg) = (theme.accent, theme.foreground);
        let base = if secondary {
            div()
                .bg(theme.secondary)
                .text_color(theme.secondary_foreground)
        } else {
            div().text_color(theme.muted_foreground)
        };
        base.id(id)
            .debug_selector(|| id.into())
            .h(px(24.))
            .flex()
            .items_center()
            .gap_1()
            .pl_2()
            .pr(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .when(open && !secondary, |d| d.bg(accent).text_color(fg))
            .map(|d| {
                if secondary {
                    let hover = theme.secondary.opacity(0.9);
                    d.hover(move |s| s.bg(hover))
                } else {
                    d.hover(move |s| s.bg(accent).text_color(fg))
                }
            })
            .child(div().min_w_0().truncate().child(label))
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(14.))
                    .flex_none()
                    .opacity(0.7),
            )
    }

    /// A radio row of the scope menu and its submenus.
    fn radio(
        id: impl Into<ElementId>,
        checked: bool,
        cx: &App,
    ) -> Stateful<Div> {
        super::popup::item(id, cx).child(
            div()
                .w(px(16.))
                .flex_none()
                .when(checked, |d| d.child(lucide(Lucide::Check).size(px(16.)))),
        )
    }

    fn render_turns(&self, turns: &[TurnSummary], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = match self.selection() {
            Selection::Turn { run_id } => Some(run_id),
            _ => None,
        };
        let rows: Vec<AnyElement> = turns
            .iter()
            .map(|turn| {
                let run = turn.run_id.clone();
                let time = crate::model::timestamp_ms(Some(&turn.completed_at));
                Self::radio(
                    SharedString::from(format!("turn-{}", turn.run_id)),
                    selected.as_deref() == Some(turn.run_id.as_str()),
                    cx,
                )
                .child(format!("Turn {}", turn.turn_count))
                .child(
                    div()
                        .ml_auto()
                        .pl_2()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(super::timeline::short_time(time)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select(Selection::Turn { run_id: run.clone() }, cx)
                }))
                .into_any_element()
            })
            .collect();
        super::popup::menu(cx)
            .id("diff-turns")
            .min_w(px(176.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    fn render_commits(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = match self.selection() {
            Selection::Commit { sha, .. } => Some(sha),
            _ => None,
        };
        let now = chrono::Utc::now();
        let disabled = |text: String, cx: &App| {
            super::popup::item(SharedString::from(format!("commits-note-{text}")), cx)
                .opacity(0.64)
                .cursor_default()
                .child(text)
                .into_any_element()
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        match &self.commits {
            None => rows.push(disabled("Loading commits...".into(), cx)),
            Some(Err(error)) => rows.push(disabled(error.clone(), cx)),
            Some(Ok((commits, truncated))) => {
                for commit in commits {
                    let sha = commit.sha.clone();
                    let base = self
                        .context
                        .as_ref()
                        .and_then(|c| self.bases.get(&c.key).cloned().flatten());
                    let checked = selected.as_deref() == Some(commit.sha.as_str());
                    rows.push(
                        h_flex()
                            .id(SharedString::from(format!("commit-{}", commit.sha)))
                            .rounded(px(4.))
                            .when(checked, |d| d.bg(theme.foreground.opacity(0.08)))
                            .child(
                                Self::radio(
                                    SharedString::from(format!("commit-pick-{}", commit.sha)),
                                    checked,
                                    cx,
                                )
                                .flex_1()
                                .min_w_0()
                                .gap_3()
                                .tooltip(tip(commit.subject.clone()))
                                .child(div().flex_1().min_w_0().truncate().child(commit.subject.clone()))
                                .child(
                                    div()
                                        .flex_none()
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(crate::model::palette::relative_label(
                                            &commit.committed_at,
                                            now,
                                        )),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select(
                                        Selection::Commit {
                                            sha: sha.clone(),
                                            base: base.clone(),
                                        },
                                        cx,
                                    )
                                })),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px_2()
                                    .font_family(theme.mono_font_family.clone())
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(commit.sha.chars().take(7).collect::<String>()),
                            )
                            .into_any_element(),
                    );
                }
                if commits.is_empty() {
                    rows.push(disabled("No commits on this branch.".into(), cx));
                } else if *truncated {
                    rows.push(disabled(
                        format!("Showing latest {} commits", commits.len()),
                        cx,
                    ));
                }
            }
        }
        super::popup::menu(cx)
            .id("diff-commits")
            .w(px(320.))
            .max_w(px(384.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    /// Hovering a plain row closes the open submenu.
    fn close_submenu(cx: &mut Context<Self>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        cx.listener(|this, hovered: &bool, _, cx| {
            if *hovered && this.submenu.is_some() {
                this.submenu = None;
                cx.notify();
            }
        })
    }

    fn render_scope(&self, label: String, turns: &[TurnSummary], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.scope_menu.open;
        let selection = self.selection();
        let turns_only = !self.is_repo(cx) && !turns.is_empty();
        // `headerCommitSha !== null && "min-w-0 shrink"`: only a commit's subject gives way.
        let commit = matches!(selection, Selection::Commit { .. });
        let trigger = Self::menu_trigger("diff-scope", label.clone(), true, open, cx)
            .max_w_full()
            .map(|d| if commit { d.min_w_0().flex_shrink(1.) } else { d.flex_none() })
            .on_click(cx.listener(|this, _, _, cx| {
                this.scope_menu.toggle();
                this.submenu = None;
                cx.notify();
            }));
        let menu = open.then(|| {
            let latest = turns.first().map(|t| t.run_id.clone());
            let on_latest = matches!(&selection, Selection::Turn { run_id } if Some(run_id) == latest.as_ref());
            let submenu_row = |id: &'static str, text: &'static str, which: Submenu, cx: &mut Context<Self>| {
                let active = self.submenu == Some(which);
                let accent = theme.accent;
                super::popup::item(id, cx)
                    .when(active, |d| d.bg(accent))
                    .child(div().w(px(16.)).flex_none())
                    .child(text)
                    .child(
                        lucide(Lucide::ChevronRight)
                            .size(px(16.))
                            .ml_auto()
                            .text_color(theme.muted_foreground),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.submenu != Some(which) {
                            this.submenu = Some(which);
                            if which == Submenu::Commits {
                                // The open menu keeps the list it opened with; a fresh one
                                // shows next time.
                                this.load_commits(cx);
                            }
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.submenu = Some(which);
                        if which == Submenu::Commits && this.commits.is_none() {
                            this.load_commits(cx);
                        }
                        cx.notify();
                    }))
            };
            let mut menu = super::popup::menu(cx).id("diff-scope-list").relative();
            if !turns_only {
                menu = menu
                    .child(
                        Self::radio("scope-changes", matches!(selection, Selection::Branch { .. }), cx)
                            .child("Changes")
                            .on_hover(Self::close_submenu(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.select_scope(false, cx))),
                    )
                    .child(
                        Self::radio("scope-uncommitted", selection == Selection::Unstaged, cx)
                            .child("Uncommitted")
                            .on_hover(Self::close_submenu(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.select_scope(true, cx))),
                    );
            }
            menu = menu.child(
                Self::radio("scope-latest", on_latest, cx)
                    .when(latest.is_none(), |d| d.opacity(0.64).cursor_default())
                    .child("Latest turn")
                    .on_hover(Self::close_submenu(cx))
                    .when_some(latest.clone(), |d, run| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.select(Selection::Turn { run_id: run.clone() }, cx)
                        }))
                    }),
            );
            menu = menu.child(submenu_row("scope-turn", "Turn", Submenu::Turns, cx));
            if !turns_only {
                menu = menu.child(submenu_row("scope-commits", "Commits", Submenu::Commits, cx));
            }
            let sub = match self.submenu {
                Some(Submenu::Turns) => Some((self.render_turns(turns, cx), 4. + 32. * if turns_only { 1. } else { 3. })),
                Some(Submenu::Commits) => Some((self.render_commits(cx), 4. + 32. * 4.)),
                None => None,
            };
            // `MenuSubPopup`: beside the row, kept inside the window.
            let pointer = self.in_submenu.clone();
            if sub.is_none() {
                pointer.set(false);
            }
            let menu = menu.children(sub.map(|(sub, top)| {
                let pointer = pointer.clone();
                div()
                    .absolute()
                    .top(px(top - 4.))
                    .left(relative(1.))
                    .ml_1()
                    .child(
                        anchored().snap_to_window_with_margin(px(8.)).child(
                            div()
                                .id("diff-submenu")
                                .occlude()
                                .on_hover(move |hovered, _, _| pointer.set(*hovered))
                                .child(sub),
                        ),
                    )
            }));
            let view = cx.entity().downgrade();
            let inside = self.in_submenu.clone();
            div()
                .absolute()
                .top(px(28.))
                .left_0()
                .child(
                    deferred(
                        anchored()
                            .anchor(Anchor::TopLeft)
                            .snap_to_window_with_margin(px(8.))
                            .child(
                                div()
                                    .id("diff-scope-menu")
                                    .occlude()
                                    .on_mouse_down_out(move |_: &MouseDownEvent, _, cx| {
                                        if inside.get() {
                                            return;
                                        }
                                        let _ = view.update(cx, |this, cx| {
                                            this.scope_menu.dismiss();
                                            this.submenu = None;
                                            cx.notify();
                                        });
                                    })
                                    .child(menu),
                            ),
                    )
                    .with_priority(2),
                )
                .into_any_element()
        });
        div()
            .relative()
            .map(|d| if commit { d.min_w_0().flex_shrink(1.) } else { d.flex_none() })
            .child(trigger)
            .children(menu)
            .into_any_element()
    }

    /// The comparison target's combobox (`ComboboxPopup` of refs).
    fn render_base(&mut self, base_label: String, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = self.base_menu.open;
        let trigger = Self::menu_trigger("diff-base", base_label.clone(), false, open, cx)
            .max_w(px(192.))
            .on_click(cx.listener(|this, _, window, cx| {
                this.base_menu.toggle();
                if this.base_menu.open {
                    let query = this.ref_query(window, cx);
                    query.update(cx, |state, cx| state.set_value("", window, cx));
                    this.load_refs(String::new(), cx);
                    let focus = query.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
                cx.notify();
            }));
        let menu = if open {
            let query_input = self.ref_query(window, cx);
            let query = query_input.read(cx).value().to_string();
            let theme = cx.theme().clone();
            let selected = self.selection().base().map(str::to_owned);
            let choices: Vec<RefChoice> = match &self.refs {
                Some((local, remote)) => {
                    let head = self
                        .preview
                        .as_ref()
                        .and_then(|p| p.head_ref.clone())
                        .unwrap_or_default();
                    let local: Vec<Ref> = local.iter().filter(|r| r.name != head).cloned().collect();
                    ref_choices(&local, remote)
                }
                None => Vec::new(),
            };
            let matching: Vec<RefChoice> = filter_choices(&choices, &query).into_iter().cloned().collect();
            let row = |id: SharedString, checked: bool, cx: &App| {
                super::popup::item(id, cx).child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .when(checked, |d| d.child(lucide(Lucide::Check).size(px(16.)))),
                )
            };
            let mut rows: Vec<AnyElement> = Vec::new();
            if query.trim().is_empty() {
                rows.push(
                    row("base-automatic".into(), selected.is_none(), cx)
                        .child(div().min_w_0().truncate().child("Automatic"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.select(Selection::Branch { base: None }, cx)
                        }))
                        .into_any_element(),
                );
            }
            for choice in &matching {
                let use_remote = choice
                    .remote
                    .as_ref()
                    .is_some_and(|r| selected.as_deref() == Some(r.name.as_str()));
                let value = if use_remote {
                    choice.remote.as_ref().map(|r| r.name.clone())
                } else {
                    choice
                        .local
                        .as_ref()
                        .or(choice.remote.as_ref())
                        .map(|r| r.name.clone())
                };
                let checked = value.is_some() && selected == value;
                let both = choice.local.is_some() && choice.remote.is_some();
                let pick = value.clone();
                let toggle_to = if use_remote {
                    choice.local.as_ref().map(|r| r.name.clone())
                } else {
                    choice.remote.as_ref().map(|r| r.name.clone())
                };
                let trailing: AnyElement = if both {
                    switch(SharedString::from(format!("base-remote-{}", choice.id)), use_remote, cx)
                    .tooltip(tip(format!("Use remote version of {}", choice.label)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(next) = toggle_to.clone() {
                            this.select(Selection::Branch { base: Some(next) }, cx);
                        }
                    }))
                    .into_any_element()
                } else if choice.remote.is_some() {
                    div()
                        .id(SharedString::from(format!("base-remote-only-{}", choice.id)))
                        .tooltip(tip("Remote only"))
                        .child(
                            lucide(Lucide::Check)
                                .size(px(12.))
                                .text_color(theme.muted_foreground),
                        )
                        .into_any_element()
                } else {
                    div().into_any_element()
                };
                rows.push(
                    row(SharedString::from(format!("base-{}", choice.id)), checked, cx)
                        .child(div().flex_1().min_w_0().truncate().pr_2().child(choice.label.clone()))
                        .child(div().w(px(32.)).flex_none().flex().justify_end().child(trailing))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(base) = pick.clone() {
                                this.select(Selection::Branch { base: Some(base) }, cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
            let empty = rows.is_empty();
            let list = super::popup::menu(cx)
                .id("diff-base-list")
                .w(px(288.))
                .max_w(px(f32::from(window.viewport_size().width) - 16.))
                .p_0()
                .overflow_hidden()
                .child(
                    div().p_1().child(
                        div()
                            .h(px(32.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.input)
                            .child(
                                Input::new(&query_input)
                                    .appearance(false)
                                    .px(px(8.))
                                    .h(px(30.))
                                    .tw_sm(),
                            ),
                    ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .border_b_1()
                        .border_color(theme.border.opacity(0.7))
                        .pl_3()
                        .pr(px(26.))
                        .pt_2()
                        .pb(px(6.))
                        .tw(10., 14.)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(div().w(px(16.)).flex_none())
                        .child(div().flex_1().child("BRANCH"))
                        .child(
                            div()
                                .w(px(32.))
                                .flex()
                                .justify_end()
                                .whitespace_nowrap()
                                .child("REMOTE"),
                        ),
                )
                .child(
                    div()
                        .id("diff-base-rows")
                        .max_h(px(256.))
                        .overflow_y_scroll()
                        .p_1()
                        .children(rows)
                        .when(empty, |d| {
                            d.child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .tw_sm()
                                    .text_color(theme.muted_foreground)
                                    .child("No matching refs."),
                            )
                        }),
                );
            let view = cx.entity().downgrade();
            Some(dropdown("diff-base-menu", 28., false, list, move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.base_menu.dismiss();
                    cx.notify();
                });
            }))
        } else {
            None
        };
        div()
            .relative()
            .min_w(px(36.))
            .flex_none()
            .child(trigger)
            .children(menu)
            .into_any_element()
    }

    fn render_toolbar(&mut self, width: f32, turns: &[TurnSummary], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let selection = self.selection();
        let preview = self.preview.clone();
        let (adds, dels) = preview.as_ref().map(|p| p.totals()).unwrap_or((0, 0));
        let shown = self.shown_files();
        let has_files = !shown.is_empty();
        let expanded = self.expanded(cx);
        let all_collapsed = preview.as_ref().is_none_or(|p| {
            shown.iter().all(|i| !expanded.contains(&p.files[*i].path))
        });
        let ignore = self.ignore_whitespace(cx);
        let head = preview
            .as_ref()
            .and_then(|p| p.head_ref.clone())
            .or_else(|| {
                self.stores
                    .streams
                    .read(cx)
                    .items
                    .get("vcs-status")
                    .and_then(|s| s.pointer("/local/refName"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "HEAD".into());
        let split = self.split(cx);
        let wrap = self.wrap(cx);
        let latest = turns.first().map(|t| t.run_id.as_str());
        let commit_sha = match &selection {
            Selection::Commit { sha, .. } => Some(sha.clone()),
            _ => None,
        };
        let commit_subject = commit_sha.as_ref().and_then(|sha| {
            preview
                .as_ref()
                .filter(|p| p.head_ref.as_deref() == Some(sha.as_str()))
                .and_then(|p| p.source.commit_subject.clone())
        });
        let scope_label = match &selection {
            Selection::Branch { .. } => "Changes".to_owned(),
            Selection::Unstaged => "Uncommitted".to_owned(),
            Selection::Commit { sha, .. } => commit_subject
                .clone()
                .unwrap_or_else(|| format!("Commit {}", sha.chars().take(7).collect::<String>())),
            Selection::Turn { run_id } if Some(run_id.as_str()) == latest => "Latest turn".to_owned(),
            Selection::Turn { run_id } => {
                let count = turns.iter().find(|t| t.run_id == *run_id).map(|t| t.turn_count);
                format!("Turn {}", count.map_or_else(|| "?".to_owned(), |c| c.to_string()))
            }
        };
        let scope = self.render_scope(scope_label, turns, cx);
        let base_label = preview
            .as_ref()
            .and_then(|p| p.base_ref.clone())
            .or_else(|| selection.base().map(str::to_owned))
            .unwrap_or_else(|| "Automatic".into());
        // `canSelectBranchBase`: only the branch scope compares against a chosen target.
        let refs = matches!(selection, Selection::Branch { .. }).then(|| {
            let refs_room = width - 16. - 8. - END_GROUP - 83. - 12.;
            let target = self.render_base(base_label.clone(), window, cx);
            let refs_tip = format!("{head} → {base_label}");
            h_flex()
                .id("diff-refs")
                .min_w_0()
                .gap_2()
                .overflow_hidden()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .map(|d| {
                    if refs_room < REFS_NARROW {
                        d.child(
                            div()
                                .id("vs")
                                .debug_selector(|| "vs".into())
                                .flex_none()
                                .tooltip(tip(refs_tip))
                                .child("vs"),
                        )
                    } else {
                        d.child(
                            h_flex()
                                .id("diff-head")
                                .min_w(px(48.))
                                .gap_2()
                                .overflow_hidden()
                                .tooltip(tip(refs_tip))
                                .child(
                                    div()
                                        .min_w_0()
                                        .max_w(px(192.))
                                        .truncate()
                                        .child(head.clone()),
                                )
                                .child(
                                    lucide(Lucide::ArrowRight)
                                        .size(px(14.))
                                        .flex_none()
                                        .opacity(0.7),
                                ),
                        )
                    }
                })
                .child(target)
        });
        let sha_label = commit_sha.as_ref().map(|sha| {
            div()
                .flex_none()
                .font_family(theme.mono_font_family.clone())
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(sha.chars().take(7).collect::<String>())
        });

        let accent = theme.accent;
        let ghost = |id: &'static str, icon: Lucide, cx: &App| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |d| d.bg(accent))
                .child(
                    lucide(icon)
                        .size(px(14.))
                        .text_color(theme::extra(cx).icon_muted),
                )
        };
        let toggle = |id: &'static str, icon: Lucide, pressed: bool, fg: Hsla| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .when(pressed, |d| d.bg(accent))
                .hover(move |d| d.bg(accent))
                .child(lucide(icon).size(px(14.)).text_color(fg.opacity(0.8)))
        };
        let segment = |id: &'static str, icon: Lucide, active: bool, label: &'static str| {
            let background = theme.background;
            let hover = theme.background.opacity(0.55);
            let fg = theme.foreground;
            div()
                .id(id)
                .debug_selector(|| id.into())
                .h(px(24.))
                .w(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(if active { fg } else { theme.muted_foreground })
                .map(|d| {
                    if active {
                        d.bg(background).shadow_xs()
                    } else {
                        d.hover(move |s| s.bg(hover).text_color(fg))
                    }
                })
                .tooltip(tip(label))
                .child(lucide(icon).size(px(14.)).opacity(0.8))
        };
        let test_count = preview
            .as_ref()
            .map_or(0, |p| p.files.iter().filter(|f| is_test_file(&f.path)).count());
        let refreshing = self.loading || self.in_flight > 0;
        let end = h_flex()
            .flex_none()
            .gap_1()
            .when(commit_sha.is_some(), |d| d.gap_0())
            .when(has_files, |d| {
                d.child(
                    h_flex()
                        .mr_1()
                        .gap_1()
                        .font_family(theme.mono_font_family.clone())
                        .tw(11., 16.)
                        .child(
                            div()
                                .text_color(extra.success_foreground)
                                .child(format!("+{adds}")),
                        )
                        .child(
                            div()
                                .text_color(extra.error_foreground)
                                .child(format!("-{dels}")),
                        ),
                )
            })
            .when(selection.is_git(), |d| {
                d.child(
                    ghost("diff-refresh", Lucide::RefreshCw, cx)
                        .tooltip(tip(if refreshing {
                            "Refreshing diff…"
                        } else {
                            "Refresh diff"
                        }))
                        .on_click(cx.listener(|this, _, _, cx| this.fetch(cx))),
                )
            })
            .when(has_files, |d| {
                d.child(
                    ghost(
                        "diff-expand-all",
                        if all_collapsed {
                            Lucide::ChevronsUpDown
                        } else {
                            Lucide::ChevronsDownUp
                        },
                        cx,
                    )
                    .tooltip(tip(if all_collapsed {
                        "Expand all files"
                    } else {
                        "Collapse all files"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx))),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .h(px(28.))
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded(px(8.))
                    .bg(theme.input.opacity(0.4))
                    .child(
                        segment("diff-stacked", Lucide::Rows3, !split, "Stacked diff view")
                            .on_click(cx.listener(|this, _, _, cx| this.set_layout(false, cx))),
                    )
                    .child(
                        segment("diff-split", Lucide::Columns2, split, "Split diff view")
                            .on_click(cx.listener(|this, _, _, cx| this.set_layout(true, cx))),
                    ),
            )
            .child(
                toggle("diff-wrap", Lucide::TextWrap, wrap, theme.foreground)
                    .tooltip(tip(if wrap {
                        "Disable line wrapping"
                    } else {
                        "Enable line wrapping"
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.wrap = Some(!wrap);
                        this.list.reset(this.lines.len() + 1);
                        cx.notify();
                    })),
            )
            .child(
                toggle("diff-whitespace", Lucide::Pilcrow, ignore, theme.foreground)
                    .tooltip(tip(if ignore {
                        "Show whitespace changes"
                    } else {
                        "Hide whitespace changes"
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ignore_whitespace = Some(!ignore);
                        this.fetch(cx);
                    })),
            )
            .when(test_count > 0, |d| {
                let hide = self.hide_tests;
                d.child(
                    toggle("diff-hide-tests", Lucide::FlaskConicalOff, hide, theme.foreground)
                        .tooltip(tip(if hide {
                            format!(
                                "Show {test_count} hidden test {}",
                                if test_count == 1 { "file" } else { "files" }
                            )
                        } else {
                            "Hide test files".to_owned()
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hide_tests = !hide;
                            this.rebuild(cx);
                        })),
                )
            })
            .when(has_files, |d| {
                d.child(
                    toggle(
                        "diff-file-tree",
                        Lucide::FolderTree,
                        self.tree_open,
                        theme.foreground,
                    )
                    .tooltip(tip(if self.tree_open {
                        "Hide file tree"
                    } else {
                        "Show file tree"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tree_open = !this.tree_open;
                        cx.notify();
                    })),
                )
            });
        h_flex()
            .h(px(28.))
            .mb_3()
            .flex_none()
            .px_2()
            .gap_2()
            .justify_between()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .overflow_hidden()
                    .child(scope)
                    .children(sha_label)
                    .children(refs),
            )
            .child(end)
            .into_any_element()
    }

    /// `DiffFileTree`: the changed files; a click opens and scrolls to one.
    fn render_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let files: Vec<FileStat> = self
            .preview
            .as_ref()
            .map(|p| self.shown_files().into_iter().map(|i| p.files[i].clone()).collect())
            .unwrap_or_default();
        let hover = theme.foreground.opacity(0.07);
        let rows: Vec<AnyElement> = files
            .into_iter()
            .enumerate()
            .map(|(index, file)| {
                let path = file.path.clone();
                h_flex()
                    .id(("diff-tree-file", index))
                    .h(px(24.))
                    .mx_2()
                    .px(px(6.))
                    .gap(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .tw(12., 18.)
                    .hover(move |d| d.bg(hover))
                    .child(super::file_icon::file_icon(&file.path, false, cx))
                    .child(
                        div().flex_1().min_w_0().truncate().child(
                            file.path
                                .rsplit('/')
                                .next()
                                .unwrap_or(&file.path)
                                .to_owned(),
                        ),
                    )
                    .tooltip(tip(file.path.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.reveal(&path, cx)))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("diff-tree")
            .w(px(TREE_WIDTH))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme.border.opacity(0.6))
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    /// `revealDiffFile`: opens the file, asks for its patch, and scrolls to it.
    fn reveal(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.expanded(cx).contains(path) {
            self.toggle_file(path, cx);
        } else if self.preview.as_ref().is_some_and(|p| p.lazy()) {
            self.want(path);
            self.pump(cx);
        }
        self.rebuild(cx);
        let preview = self.preview.clone();
        let index = self.lines.iter().position(|line| match line {
            DiffLine::File { index, .. } => preview
                .as_ref()
                .and_then(|p| p.files.get(*index))
                .is_some_and(|f| f.path == path),
            _ => false,
        });
        if let Some(index) = index {
            self.list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
    }

    /// `DiffFileLoadingBoundary`: header skeletons for the files not read yet; drawing it (the
    /// list draws only what is near the view) asks for the next batch.
    fn render_boundary(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(preview) = self.preview.clone().filter(|p| p.lazy()) else {
            return div().h(px(1.)).into_any_element();
        };
        let remaining = preview
            .files
            .iter()
            .filter(|f| !matches!(self.patches.get(&f.path), Some(FilePatch::Ready { .. } | FilePatch::Failed)))
            .count();
        if remaining == 0 {
            return div().h(px(1.)).into_any_element();
        }
        let view = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = view.update(cx, |this, cx| {
                if this.queue.is_empty() && this.in_flight == 0 {
                    this.load_next(cx);
                }
            });
        });
        let theme = cx.theme().clone();
        let skeleton = theme.muted;
        let pill = move |width: f32| div().h(px(12.)).w(px(width)).rounded_full().bg(skeleton);
        v_flex()
            .id("diff-loading")
            .debug_selector(|| "Loading diff…".into())
            .children((0..remaining.min(4)).map(|i| {
                h_flex()
                    .h(px(32.))
                    .gap_2()
                    .px_2()
                    .pr_3()
                    .border_b_1()
                    .border_color(theme.border.opacity(0.4))
                    .child(
                        div()
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(10.)).rounded(px(3.)).bg(skeleton)),
                    )
                    .child(div().size(px(20.)).rounded(px(4.)).bg(skeleton))
                    .child(pill([160., 200., 240., 180.][i % 4]))
                    .child(
                        h_flex()
                            .ml_auto()
                            .gap_2()
                            .child(pill(20.))
                            .child(pill(20.)),
                    )
            }))
            .into_any_element()
    }

    fn render_notices(&self, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let strip = |text: &'static str| {
            div()
                .flex_none()
                .border_b_1()
                .border_color(theme.border.opacity(0.7))
                .bg(theme.muted.opacity(0.4))
                .px_3()
                .py(px(6.))
                .tw_2xs()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element()
        };
        let mut notices = Vec::new();
        let Some(preview) = &self.preview else {
            return notices;
        };
        if preview.source.incomplete {
            notices.push(strip(if self.error.is_some() {
                "Showing tracked changes. Untracked changes could not be loaded. Refresh to retry."
            } else {
                "Showing tracked changes. Checking untracked files..."
            }));
        }
        if preview.truncated && !preview.lazy() {
            notices.push(strip(if self.selection().is_git() && !preview.files.is_empty() {
                "This preview exceeds the size limit. Changes shown are incomplete. Totals include all changes."
            } else {
                "This preview exceeds the size limit. Changes shown are incomplete."
            }));
        }
        notices
    }
}

/// `ui/switch.tsx` at `--thumb-size: 12px`.
fn switch(id: SharedString, checked: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let thumb = if !checked && theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.background
    };
    div()
        .id(id)
        .flex_none()
        .w(px(26.))
        .h(px(16.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded_full()
        .cursor_pointer()
        .bg(if checked { theme.primary } else { theme.input })
        .when(checked, |d| d.justify_end())
        .child(div().size(px(12.)).rounded_full().bg(thumb).shadow_sm())
}

/// The message inside an RPC failure, as the web's error text shows it.
fn rpc_message(error: &str) -> String {
    error
        .find('{')
        .and_then(|start| serde_json::from_str::<Value>(&error[start..]).ok())
        .and_then(|cause| {
            fn find(value: &Value) -> Option<String> {
                match value {
                    Value::Object(map) => map
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .or_else(|| map.values().find_map(find)),
                    Value::Array(items) => items.iter().find_map(find),
                    _ => None,
                }
            }
            find(&cause)
        })
        .unwrap_or_else(|| error.trim_start_matches("rpc failure: ").to_owned())
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug::render("diff");
        if self.stale && self.visible(cx) {
            self.stale = false;
            self.fetch(cx);
        }
        let theme = cx.theme().clone();
        let turns = self.turns(cx);
        let selection = self.selection();
        // A turn that went away hands the selection to the latest one (`reconcileTurnSelection`).
        if let Selection::Turn { run_id } = &selection
            && !turns.is_empty()
            && !turns.iter().any(|t| t.run_id == *run_id)
        {
            let latest = turns[0].run_id.clone();
            self.select(Selection::Turn { run_id: latest }, cx);
        }
        let selection = self.selection();
        let is_repo = self.is_repo(cx);
        let width = super::right_panel::inline_width(&self.stores, window, cx).max(360.);
        let message = |text: String| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_5()
                .text_center()
                .tw_xs()
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(text)
                .into_any_element()
        };
        let no_folder = self.context.as_ref().is_none_or(|c| c.cwd.is_none());
        let shown = self.shown_files();
        let test_count = self
            .preview
            .as_ref()
            .map_or(0, |p| p.files.iter().filter(|f| is_test_file(&f.path)).count());
        let body: AnyElement = if no_folder {
            message("Select a thread to inspect turn diffs.".into())
        } else if !is_repo && turns.is_empty() {
            message("Turn diffs are unavailable because this project is not a git repository.".into())
        } else if !selection.is_git() && turns.is_empty() {
            message("No completed turns yet.".into())
        } else if self.preview.is_none() {
            match (&self.error, self.loading) {
                (Some(error), false) => div()
                    .px_3()
                    .child(
                        div()
                            .mb_2()
                            .tw_2xs()
                            .text_color(theme::extra(cx).error_foreground.opacity(0.8))
                            .child(error.clone()),
                    )
                    .into_any_element(),
                _ => message(
                    match &selection {
                        Selection::Turn { .. } => "Loading checkpoint diff...",
                        Selection::Unstaged => "Loading uncommitted changes...",
                        Selection::Commit { .. } => "Loading commit...",
                        Selection::Branch { .. } => "Loading changes...",
                    }
                    .into(),
                ),
            }
        } else if self.preview.as_ref().is_some_and(|p| p.files.is_empty()) {
            message(if self.preview.as_ref().is_some_and(|p| p.truncated) {
                "No patch available for this selection.".into()
            } else {
                "No net changes in this selection.".into()
            })
        } else if shown.is_empty() && test_count > 0 {
            let link = theme.foreground;
            h_flex()
                .flex_1()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap_2()
                .px_3()
                .tw_xs()
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(format!(
                    "{test_count} test {} hidden",
                    if test_count == 1 { "file" } else { "files" }
                ))
                .child(
                    div()
                        .id("diff-show-tests")
                        .cursor_pointer()
                        .text_color(link)
                        .underline()
                        .child("Show test files")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.hide_tests = false;
                            this.rebuild(cx);
                        })),
                )
                .into_any_element()
        } else {
            let lines = self.lines.clone();
            let preview = self.preview.clone();
            let wrap = self.wrap(cx);
            let lazy = preview.as_ref().is_some_and(|p| p.lazy());
            let view = cx.entity().downgrade();
            let toggle: Toggle = {
                let view = view.clone();
                Rc::new(move |path: &str, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.toggle_file(path, cx));
                })
            };
            let retry: Toggle = {
                let view = view.clone();
                Rc::new(move |path: &str, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.retry(path, cx));
                })
            };
            // `openDiffFilePrimaryAction`: a turn's or the branch's file opens in the Files tab.
            let open: Toggle = {
                let stores = self.stores.clone();
                Rc::new(move |path: &str, cx: &mut App| {
                    super::right_panel::open_file(&stores, path, cx);
                })
            };
            let list = list(self.list.clone(), move |index, _, cx| {
                let Some(view) = view.upgrade() else {
                    return div().into_any_element();
                };
                if index == lines.len() {
                    return view.update(cx, |this, cx| this.render_boundary(cx));
                }
                let line = &lines[index];
                if let (DiffLine::File { index: file_index, expanded }, Some(preview)) = (line, &preview) {
                    let Some(file) = preview.files.get(*file_index).cloned() else {
                        return div().into_any_element();
                    };
                    let status = if lazy {
                        match view.read(cx).patches.get(&file.path) {
                            Some(FilePatch::Failed) => Some(FileStatus::Failed),
                            Some(FilePatch::Ready { truncated: true, .. }) => Some(FileStatus::Partial),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    return Self::render_file_with(
                        &file,
                        index,
                        *expanded,
                        status,
                        toggle.clone(),
                        Some(retry.clone()),
                        Some(open.clone()),
                        cx,
                    );
                }
                let file = |i: usize, _: &App| preview.as_ref().and_then(|p| p.files.get(i)).cloned();
                Self::render_line(line, index, wrap, &file, toggle.clone(), cx)
            })
            .flex_1()
            .min_h_0()
            .size_full();
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(list)
                        .child(super::widgets::scrollbar("diff-scrollbar", &self.list, cx)),
                )
                .when(self.tree_open, |d| d.child(self.render_tree(cx)))
                .into_any_element()
        };
        let toolbar = self.render_toolbar(width, &turns, window, cx);
        v_flex()
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .child(toolbar)
            .children(self.render_notices(cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::rpc_message;

    #[test]
    fn rpc_failures_show_their_message() {
        assert_eq!(
            rpc_message(r#"rpc failure: {"_tag":"Fail","error":{"_tag":"VcsError","message":"Not a repository"}}"#),
            "Not a repository"
        );
        assert_eq!(rpc_message("rpc failure: boom"), "boom");
    }
}
