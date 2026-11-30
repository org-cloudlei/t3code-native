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
    read_at: Option<Instant>,
    generation: u64,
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
        let stores = Stores::get(cx);
        let slot = self.slot_mut(reference);
        slot.diff_pending = true;
        slot.diff_error = None;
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
                slot.diff_pending = false;
                match error {
                    Some(error) if patch.is_empty() => slot.diff_error = Some(error),
                    _ => slot.diff = Some(Rc::new(DiffPreview::from_patch(&patch, truncated))),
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
        let head = slot.detail.as_ref().and_then(|d| d.head_sha.clone());
        let mut input = reference.with(json!({"action": action}));
        // `mergeHeadPin`: a merge refuses when the head moved since it was shown.
        if action == "merge"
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
                    Ok(_) => Toast::success(success_label(&action, term.singular, term.title)),
                    Err(error) => Toast::error(crate::model::change_request::action_failure_label(
                        &action,
                        term.singular,
                    ))
                    .error_description(error.clone()),
                };
                if report || result.is_err() {
                    Stores::get(cx).show_toast(toast, cx);
                }
                // A list row's quick action leaves the list to read again; a shown detail reads.
                if this.slot(&reference).is_some_and(|s| s.detail.is_some()) {
                    this.load(&reference, true, cx);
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
                    Stores::get(cx).show_toast(Toast::error("Could not merge this pull request"), cx);
                    return;
                };
                let allowed = detail.allowed_merge_methods();
                if allowed.is_empty() {
                    let toast = Toast::error("Could not merge this pull request")
                        .error_description("No merge method is available for this repository.");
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
                        Toast::error("Could not post the comment").error_description(error),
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

/// `actionSuccessLabels`.
fn success_label(action: &str, term: &str, title: &str) -> String {
    match action {
        "merge" => "Merge requested".into(),
        "ready" => "Marked ready for review".into(),
        "draft" => "Converted to draft".into(),
        "close" => format!("{title} closed"),
        "reopen" => format!("{title} reopened"),
        "update-branch" => "Branch updated with the base branch".into(),
        "enable-auto-merge" => "Auto-merge enabled".into(),
        "disable-auto-merge" => "Auto-merge disabled".into(),
        "revert" => format!("Revert {term} opened"),
        "delete-branch" => "Branch deleted".into(),
        _ => "Workflows approved".into(),
    }
}
