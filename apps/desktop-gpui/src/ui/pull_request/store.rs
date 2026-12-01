//! The reads every pull request surface shares (`state/pullRequests.ts`'s environment queries):
//! one detail, activity, checks, change breakdown and diff per pull request, read once and kept
//! while anything shows it, so the panel, its tab icon and the details card row agree.

use crate::model::change_request::{Activity, Breakdown, ChecksRead, Detail, Reference, term};
use crate::model::diff::DiffPreview;
use crate::state::{Stores, Toast};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// `useLiveRefresh`: a pull request shown again after this long reads again.
const STALE: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Slot {
    pub reference: Option<Reference>,
    pub detail: Option<Rc<Detail>>,
    pub detail_error: Option<String>,
    pub not_found: bool,
    pub detail_pending: bool,
    pub activity: Option<Rc<Activity>>,
    pub activity_error: Option<String>,
    pub activity_pending: bool,
    pub checks: Option<ChecksRead>,
    pub breakdown: Option<Breakdown>,
    pub diff: Option<Rc<DiffPreview>>,
    pub diff_pending: bool,
    pub diff_error: Option<String>,
    /// The action in flight (`pendingAction`).
    pub action: Option<String>,
    /// A host refresh (`pullRequests.invalidate`) in flight.
    pub refreshing: bool,
    pub commenting: bool,
    /// Commit-scoped diffs of the Code tab's scope selector, by commit.
    pub commit_diffs: HashMap<String, DiffRead>,
    /// `pullRequests.filesViewed` and the presses not yet read back.
    pub files_viewed: crate::model::pr_review::FilesViewed,
    files_viewed_read: bool,
    /// `pullRequests.stack`: the native stack this pull request is a layer of, once asked.
    pub stack: Option<Value>,
    pub stack_error: Option<String>,
    pub stack_fresh: bool,
    stack_asked: bool,
    /// The head the reader was shown, which a merge is pinned to (`mergeHeadPin`).
    pub shown_head: Option<String>,
    /// `pullRequests.reviewGuide`.
    pub guide: Option<crate::model::pr_review::GuideResult>,
    pub guide_error: Option<String>,
    pub guide_pending: bool,
    pub guide_starting: bool,
    guide_read_at: Option<Instant>,
    read_at: Option<Instant>,
    generation: u64,
}

/// One commit's diff, read when the scope selector picks it.
#[derive(Default)]
pub struct DiffRead {
    pub diff: Option<Rc<DiffPreview>>,
    pub pending: bool,
    pub error: Option<String>,
}

impl Slot {
    /// `resolvePullRequestDetailChecks`: a newer checks read replaces the detail's checks.
    pub fn checks(&self) -> Vec<crate::model::change_request::Check> {
        match (&self.checks, &self.detail) {
            (Some(read), _) => read.checks.clone(),
            (None, Some(detail)) => detail.checks.clone(),
            _ => Vec::new(),
        }
    }
}

pub struct PullRequests {
    slots: HashMap<String, Slot>,
    /// Views outside the panel that draw a slot (the details card's row), repainted as reads
    /// land.
    watchers: std::collections::HashSet<EntityId>,
}

struct Global(Entity<PullRequests>);

impl gpui_kit::Global for Global {}

pub fn store(cx: &mut App) -> Entity<PullRequests> {
    if let Some(global) = cx.try_global::<Global>() {
        return global.0.clone();
    }
    let entity = cx.new(|cx: &mut Context<PullRequests>| {
        cx.observe_self(|this, cx| {
            let watchers: Vec<EntityId> = this.watchers.iter().copied().collect();
            cx.defer(move |cx| {
                for view in watchers {
                    App::notify(cx, view);
                }
            });
        })
        .detach();
        PullRequests {
            slots: HashMap::new(),
            watchers: Default::default(),
        }
    });
    cx.set_global(Global(entity.clone()));
    entity
}

pub fn read(cx: &App) -> Option<&PullRequests> {
    cx.try_global::<Global>().map(|g| g.0.read(cx))
}

impl PullRequests {
    /// Repaints `view` whenever a read lands.
    pub fn watch(&mut self, view: EntityId) {
        self.watchers.insert(view);
    }

    pub fn slot(&self, reference: &Reference) -> Option<&Slot> {
        self.slots.get(&reference.key())
    }

    fn slot_mut(&mut self, reference: &Reference) -> &mut Slot {
        let slot = self.slots.entry(reference.key()).or_default();
        slot.reference.get_or_insert_with(|| reference.clone());
        slot
    }

    /// Reads what has not been read, or was read too long ago.
    pub fn ensure(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        let stale = slot.read_at.is_none_or(|at| at.elapsed() > STALE);
        if slot.detail_pending || !stale {
            return;
        }
        self.load(reference, false, cx);
    }

    /// The detail with its activity, checks and breakdown (`refreshDetail`).
    pub fn load(&mut self, reference: &Reference, refresh: bool, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        let slot = self.slot_mut(reference);
        slot.generation += 1;
        slot.detail_pending = true;
        slot.activity_pending = slot.activity.is_none() || refresh;
        slot.read_at = Some(Instant::now());
        let generation = slot.generation;
        let input = reference.to_json();
        let calls = [
            ("pullRequests.detail", 0),
            ("pullRequests.activity", 1),
            ("pullRequests.checks", 2),
            ("pullRequests.changeBreakdown", 3),
        ];
        for (tag, part) in calls {
            let reply = stores.client.call_with_reply(tag, input.clone());
            let reference = reference.clone();
            cx.spawn(async move |this, cx| {
                let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
                let _ = this.update(cx, |this, cx| {
                    let slot = this.slot_mut(&reference);
                    if slot.generation != generation {
                        return;
                    }
                    match (part, result) {
                        (0, Ok(value)) => {
                            slot.detail_pending = false;
                            slot.detail_error = None;
                            slot.not_found = false;
                            match Detail::parse(&value) {
                                Some(detail) => slot.detail = Some(Rc::new(detail)),
                                None => slot.detail_error = Some("The server sent a pull request this app cannot read.".into()),
                            }
                        }
                        (0, Err(error)) => {
                            slot.detail_pending = false;
                            slot.not_found = error.contains("not-found") || error.contains("Not Found");
                            slot.detail_error = Some(error);
                        }
                        (1, Ok(value)) => {
                            slot.activity_pending = false;
                            slot.activity_error = None;
                            slot.activity = serde_json::from_value(value).ok().map(Rc::new);
                        }
                        (1, Err(error)) => {
                            slot.activity_pending = false;
                            slot.activity_error = Some(error);
                        }
                        (2, Ok(value)) => {
                            slot.checks = (!value.is_null())
                                .then(|| serde_json::from_value(value).ok())
                                .flatten();
                        }
                        (3, Ok(value)) => {
                            slot.breakdown = (!value.is_null())
                                .then(|| serde_json::from_value(value).ok())
                                .flatten();
                        }
                        _ => {}
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if refresh && self.slots.get(&reference.key()).is_some_and(|s| s.diff.is_some()) {
            self.load_diff(reference, cx);
        }
        if refresh && self.slots.get(&reference.key()).is_some_and(|s| s.files_viewed_read) {
            self.load_files_viewed(reference, cx);
        }
        if refresh && self.slots.get(&reference.key()).is_some_and(|s| s.stack_asked) {
            self.load_stack(reference, cx);
        }
        cx.notify();
    }

    /// `refreshFromHost`: asks the host again instead of a shared recent read.
    pub fn refresh_from_host(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        let slot = self.slot_mut(reference);
        if slot.refreshing {
            return;
        }
        slot.refreshing = true;
        let reply = stores
            .client
            .call_with_reply("pullRequests.invalidate", json!({"reference": reference.to_json()}));
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let _ = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.slot_mut(&reference).refreshing = false;
                this.load(&reference, true, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The Code tab's diff (`POST /api/pull-requests/diff`), every page of it.
    pub fn ensure_diff(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        if slot.diff.is_some() || slot.diff_pending || slot.diff_error.is_some() {
            return;
        }
        self.load_diff(reference, cx);
    }

    pub fn load_diff(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        slot.diff_pending = true;
        slot.diff_error = None;
        self.read_patch(reference, None, cx);
    }

    /// The Code tab's scope picked one commit: its own diff, read once.
    pub fn ensure_commit_diff(&mut self, reference: &Reference, commit: &str, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        let read = slot.commit_diffs.entry(commit.to_owned()).or_default();
        if read.diff.is_some() || read.pending || read.error.is_some() {
            return;
        }
        read.pending = true;
        self.read_patch(reference, Some(commit.to_owned()), cx);
    }

    fn read_patch(&mut self, reference: &Reference, commit: Option<String>, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let mut patch = String::new();
            let mut truncated = false;
            let mut cursor: Option<String> = None;
            let error = loop {
                let mut input = reference.to_json();
                if let Some(cursor) = &cursor {
                    input["cursor"] = json!(cursor);
                }
                if let Some(commit) = &commit {
                    input["commit"] = json!(commit);
                }
                let reply = stores.client.post("/api/pull-requests/diff", input);
                match reply.recv().await {
                    Ok(Ok(value)) => {
                        if let Some(text) = value.get("patch").and_then(Value::as_str) {
                            if !patch.is_empty() && !patch.ends_with('\n') {
                                patch.push('\n');
                            }
                            patch.push_str(text);
                        }
                        truncated |= value.get("truncated").and_then(Value::as_bool) == Some(true);
                        cursor = value
                            .get("nextCursor")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        if cursor.is_none() {
                            break None;
                        }
                    }
                    Ok(Err(error)) => break Some(error),
                    Err(_) => break Some("The server did not answer.".to_owned()),
                }
            };
            let _ = this.update(cx, |this, cx| {
                let slot = this.slot_mut(&reference);
                let parsed = match error {
                    Some(error) if patch.is_empty() => Err(error),
                    _ => Ok(Rc::new(DiffPreview::from_patch(&patch, truncated))),
                };
                match commit {
                    None => {
                        slot.diff_pending = false;
                        match parsed {
                            Err(error) => slot.diff_error = Some(error),
                            Ok(diff) => slot.diff = Some(diff),
                        }
                    }
                    Some(commit) => {
                        let read = slot.commit_diffs.entry(commit).or_default();
                        read.pending = false;
                        match parsed {
                            Err(error) => read.error = Some(error),
                            Ok(diff) => read.diff = Some(diff),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `perform(action)` (`usePullRequestActionRunner`): runs one action, says how it went, and
    /// reads the pull request again.
    pub fn run_action(
        &mut self,
        reference: &Reference,
        action: &str,
        merge_method: Option<String>,
        update_method: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.run_action_then(reference, action, merge_method, update_method, true, |_, _| {}, cx);
    }

    /// `run_action`, saying how it went once it settles; a quiet run leaves the toast to the
    /// caller, as a sweep of closes reports once for all of them.
    #[allow(clippy::too_many_arguments)]
    pub fn run_action_then(
        &mut self,
        reference: &Reference,
        action: &str,
        merge_method: Option<String>,
        update_method: Option<String>,
        report: bool,
        done: impl FnOnce(bool, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let stores = Stores::get(cx);
        let slot = self.slot_mut(reference);
        if slot.action.is_some() {
            return;
        }
        slot.action = Some(action.to_owned());
        let provider = slot.detail.as_ref().map(|d| d.provider.clone()).unwrap_or_default();
        let head = slot.shown_head.clone().or_else(|| slot.detail.as_ref().and_then(|d| d.head_sha.clone()));
        let mut input = reference.with(json!({"action": action}));
        // `mergeHeadPin`: a merge refuses when the head moved since it was shown.
        if (action == "merge" || action == "enable-auto-merge")
            && let Some(head) = head
        {
            input["expectedHeadSha"] = json!(head);
        }
        if let Some(method) = merge_method {
            input["mergeMethod"] = json!(method);
        }
        if let Some(method) = update_method {
            input["updateMethod"] = json!(method);
        }
        let reply = stores.client.call_with_reply("pullRequests.runAction", input);
        let reference = reference.clone();
        let action = action.to_owned();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                this.slot_mut(&reference).action = None;
                let term = term(&provider);
                let toast = match &result {
                    Ok(_) => Toast::success(success_label(&action, term)),
                    Err(error) => Toast::error(crate::model::change_request::action_failure_label(&action, term))
                    .error_description(error.clone()),
                };
                if report || result.is_err() {
                    Stores::get(cx).show_toast(toast, cx);
                }
                // A list row's quick action leaves the list to read again; a shown detail reads.
                // Updating a branch changes what the host has, so its caches are refreshed too.
                if this.slot(&reference).is_some_and(|s| s.detail.is_some()) {
                    if action == "update-branch" && result.is_ok() {
                        this.refresh_from_host(&reference, cx);
                    } else {
                        this.load(&reference, true, cx);
                    }
                }
            });
            let ok = result.is_ok();
            cx.update(|cx| done(ok, cx));
        })
        .detach();
        cx.notify();
    }

    /// A list row's quick action (`PullRequestSpeedActions`): a merge reads the detail first for
    /// the methods the repository allows (`resolveMergeMethod`).
    pub fn quick_action(
        &mut self,
        reference: &Reference,
        action: &str,
        report: bool,
        done: impl FnOnce(bool, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if action != "merge" {
            self.run_action_then(reference, action, None, None, report, done, cx);
            return;
        }
        let stores = Stores::get(cx);
        let reply = stores.client.call_with_reply("pullRequests.detail", reference.to_json());
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let detail = reply.recv().await.ok().and_then(|r| r.ok()).and_then(|v| Detail::parse(&v));
            let _ = this.update(cx, |this, cx| {
                let Some(detail) = detail else {
                    let failed = crate::model::change_request::action_failure_label("merge", term("github"));
                    Stores::get(cx).show_toast(Toast::error(failed), cx);
                    return;
                };
                let allowed = detail.allowed_merge_methods();
                if allowed.is_empty() {
                    let failed = crate::model::change_request::action_failure_label("merge", term(&detail.provider));
                    let toast = Toast::error(failed)
                        .error_description(crate::i18n::t("No merge method is available for this repository."));
                    Stores::get(cx).show_toast(toast, cx);
                    return;
                }
                let server = Stores::get(cx)
                    .config
                    .read(cx)
                    .config
                    .settings
                    .get("pullRequestMergeMethod")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let method = crate::model::change_request::resolve_merge_method(&allowed, &[server.as_deref()]);
                this.slot_mut(&reference).detail = Some(Rc::new(detail));
                this.run_action_then(&reference, "merge", Some(method), None, report, done, cx);
            });
        })
        .detach();
    }

    /// `pullRequests.comment`: posts a conversation comment.
    pub fn comment(&mut self, reference: &Reference, body: String, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        self.slot_mut(reference).commenting = true;
        let reply = stores
            .client
            .call_with_reply("pullRequests.comment", reference.with(json!({"body": body})));
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let ok = result.is_ok();
            let _ = this.update(cx, |this, cx| {
                this.slot_mut(&reference).commenting = false;
                if let Err(error) = result {
                    Stores::get(cx).show_toast(
                        Toast::error(crate::i18n::t("Could not post the comment")).error_description(error),
                        cx,
                    );
                } else {
                    this.load(&reference, true, cx);
                }
                cx.notify();
            });
            cx.update(|cx| done(ok, cx));
        })
        .detach();
        cx.notify();
    }
}

impl PullRequests {
    pub fn set_shown_head(&mut self, reference: &Reference, head: Option<String>) {
        self.slot_mut(reference).shown_head = head;
    }

    /// `pullRequests.filesViewed`, once the Code tab shows a change whose host keeps them.
    pub fn ensure_files_viewed(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        if self.slot_mut(reference).files_viewed_read {
            return;
        }
        self.load_files_viewed(reference, cx);
    }

    fn load_files_viewed(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        self.slot_mut(reference).files_viewed_read = true;
        let reply = Stores::get(cx).client.call_with_reply("pullRequests.filesViewed", reference.to_json());
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                let viewed = &mut this.slot_mut(&reference).files_viewed;
                match result {
                    Ok(value) => {
                        let states: HashMap<String, String> = value
                            .get("files")
                            .and_then(Value::as_array)
                            .map(|files| {
                                files
                                    .iter()
                                    .filter_map(|f| Some((f.get("path")?.as_str()?.to_owned(), f.get("state")?.as_str()?.to_owned())))
                                    .collect()
                            })
                            .unwrap_or_default();
                        // A press the read has caught up with no longer needs its overlay.
                        viewed.overlay.retain(|path, pressed| (states.get(path).is_some_and(|s| s == "viewed")) != *pressed);
                        viewed.states = Some(states);
                        viewed.truncated = value.get("truncated").and_then(Value::as_bool) == Some(true);
                        viewed.error = None;
                    }
                    Err(error) => viewed.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `setViewed`: the press shows at once and is sent; a refusal takes it back.
    pub fn set_files_viewed(&mut self, reference: &Reference, paths: Vec<String>, viewed: bool, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let slot = self.slot_mut(reference);
        for path in &paths {
            slot.files_viewed.overlay.insert(path.clone(), viewed);
        }
        let files: Vec<Value> = paths.iter().map(|p| json!({"path": p, "viewed": viewed})).collect();
        let reply = Stores::get(cx)
            .client
            .call_with_reply("pullRequests.setFilesViewed", reference.with(json!({"files": files})));
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    let overlay = &mut this.slot_mut(&reference).files_viewed.overlay;
                    for path in &paths {
                        if overlay.get(path) == Some(&viewed) {
                            overlay.remove(path);
                        }
                    }
                    Stores::get(cx).show_toast(
                        Toast::error(crate::i18n::t("Could not update viewed files"))
                            .error_description(error),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `usePullRequestStack`: read once a detail on a host with stacks shows.
    pub fn ensure_stack(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        if self.slot_mut(reference).stack_asked {
            return;
        }
        self.load_stack(reference, cx);
    }

    pub fn load_stack(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        slot.stack_asked = true;
        slot.stack_fresh = false;
        // `pullRequestStackReference`: the host the change's link names, where the ref has none.
        let mut input = reference.to_json();
        if reference.host.is_none()
            && let Some(link) = slot.detail.as_ref().and_then(|d| crate::model::change_request::parse_change_request_url(&d.url))
        {
            input["host"] = json!(link.host);
        }
        let reply = Stores::get(cx).client.call_with_reply("pullRequests.stack", input);
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                let slot = this.slot_mut(&reference);
                match result {
                    Ok(value) => {
                        slot.stack = (!value.is_null() && value.get("layers").is_some()).then_some(value);
                        slot.stack_error = None;
                        slot.stack_fresh = true;
                    }
                    Err(error) => slot.stack_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `pullRequests.reviewGuide`.
    pub fn load_guide(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        if slot.guide_pending {
            return;
        }
        slot.guide_pending = true;
        slot.guide_read_at = Some(Instant::now());
        let reply = Stores::get(cx).client.call_with_reply("pullRequests.reviewGuide", reference.to_json());
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                let mut slot = this.slot_mut(&reference);
                slot.guide_pending = false;
                match result {
                    Ok(value) => {
                        let result = crate::model::pr_review::GuideResult::parse(&value);
                        super::guide::on_read(&reference, &result, cx);
                        slot = this.slot_mut(&reference);
                        slot.guide = Some(result);
                        slot.guide_error = None;
                    }
                    Err(error) => slot.guide_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Reads the guide again when the last read is older than a running guide needs
    /// (`RUN_POLL_MS`), or older than `STALE` otherwise.
    pub fn ensure_guide(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        let running = slot.guide.as_ref().is_some_and(|g| g.running());
        let wait = if running { Duration::from_secs(5) } else { STALE };
        if slot.guide_read_at.is_none_or(|at| at.elapsed() > wait) {
            self.load_guide(reference, cx);
        }
    }

    /// `pullRequests.generateReviewGuide`, watched until it settles (`useReviewGuideWriter`).
    pub fn write_guide(&mut self, reference: &Reference, title: Option<String>, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        if slot.guide_starting || slot.guide.as_ref().is_some_and(|g| g.running()) {
            return;
        }
        slot.guide_starting = true;
        let previous_at = slot.guide.as_ref().and_then(|g| g.guide.as_ref()).map(|g| g.generated_at.clone());
        let previous_failed = slot.guide.as_ref().and_then(|g| match &g.run {
            Some(crate::model::pr_review::GuideRun::Failed { failed_at, .. }) => Some(failed_at.clone()),
            _ => None,
        });
        let reply = Stores::get(cx).client.call_with_reply("pullRequests.generateReviewGuide", reference.to_json());
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                this.slot_mut(&reference).guide_starting = false;
                match result {
                    Err(error) => {
                        Stores::get(cx).show_toast(
                            Toast::error(crate::i18n::t("Could not start a review guide")).description(readable_failure(
                                &error,
                                &crate::i18n::t("Check the review guide model in Settings → Source control & issues."),
                            )),
                            cx,
                        );
                    }
                    Ok(_) => super::guide::watch(&reference, title, previous_at, previous_failed, cx),
                }
                this.load_guide(&reference, cx);
            });
        })
        .detach();
        cx.notify();
    }
}

/// `readableFailure`: the host's own words, or the hint when they say nothing useful.
pub fn readable_failure(error: &str, hint: &str) -> String {
    let detail = error.trim();
    let detail = detail
        .strip_prefix("Pull request operation ")
        .and_then(|rest| rest.split_once(" failed:").map(|(_, d)| d.trim()))
        .unwrap_or(detail);
    let noise = detail.is_empty()
        || detail.eq_ignore_ascii_case("unknown error")
        || detail.to_lowercase().ends_with("command failed")
        || detail.to_lowercase().starts_with("exited with");
    if noise {
        return hint.to_owned();
    }
    if detail.chars().count() <= 320 {
        detail.to_owned()
    } else {
        format!("{}…", detail.chars().take(319).collect::<String>())
    }
}

/// One RPC whose answer goes to `done`; for writes the panel settles itself.
pub fn call(tag: &'static str, input: Value, done: impl FnOnce(Result<Value, String>, &mut App) + 'static, cx: &mut App) {
    let reply = Stores::get(cx).client.call_with_reply(tag, input);
    answer(reply, done, cx);
}

/// `call` on one environment, whatever the input names.
pub fn call_on(
    env: &crate::environment::EnvId,
    tag: &'static str,
    input: Value,
    done: impl FnOnce(Result<Value, String>, &mut App) + 'static,
    cx: &mut App,
) {
    let reply = Stores::get(cx).client.on(env).call_with_reply(tag, input);
    answer(reply, done, cx);
}

fn answer(
    reply: async_channel::Receiver<Result<Value, String>>,
    done: impl FnOnce(Result<Value, String>, &mut App) + 'static,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
        cx.update(|cx| done(result, cx));
    })
    .detach();
}

/// `actionSuccessLabels`.
fn success_label(action: &str, term: crate::model::change_request::Term) -> String {
    use crate::i18n::{t, t_with};
    let term = [("term", term.kind())];
    match action {
        "merge" => t("Merge requested"),
        "ready" => t("Marked ready for review"),
        "draft" => t("Converted to draft"),
        "close" => t_with("{term, select, mr {Merge request} cr {Change request} other {Pull request}} closed", &term),
        "reopen" => t_with("{term, select, mr {Merge request} cr {Change request} other {Pull request}} reopened", &term),
        "update-branch" => t("Branch updated with the base branch"),
        "enable-auto-merge" => t("Auto-merge enabled"),
        "disable-auto-merge" => t("Auto-merge disabled"),
        "revert" => t_with(
            "Revert {term, select, mr {merge request} cr {change request} other {pull request}} opened",
            &term,
        ),
        "delete-branch" => t("Branch deleted"),
        _ => t("Workflows approved"),
    }
}
