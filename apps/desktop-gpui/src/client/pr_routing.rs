//! Pull request routing (`state/pullRequestRouting.ts`): a pull request read or action may be
//! answered by another environment this device trusts, when that environment signs in to the
//! same source control host as the same account. Credentials stay on their environments; only a
//! verified host and account cross the wire.

use crate::environment::EnvId;
use crate::environment::pr_routing::{Permission, Trust};
use crate::i18n::t;
use futures_util::future::{BoxFuture, FutureExt, Shared};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

const READS: [&str; 12] = [
    "pullRequests.summary",
    "pullRequests.stack",
    "pullRequests.detail",
    "pullRequests.preview",
    "pullRequests.checks",
    "pullRequests.activity",
    "pullRequests.threadComments",
    "pullRequests.diffFileContents",
    "pullRequests.filesViewed",
    "pullRequests.changeBreakdown",
    "pullRequests.reviewerCandidates",
    "pullRequests.labelCandidates",
];
// Review guides are not routed: each server keeps its own, so another server answering would
// report none, or start a run nobody on the pull request's own server can see.
const WRITES: [&str; 11] = [
    "pullRequests.setFilesViewed",
    "pullRequests.runAction",
    "pullRequests.update",
    "pullRequests.comment",
    "pullRequests.updateComment",
    "pullRequests.submitReview",
    "pullRequests.replyToThread",
    "pullRequests.setReaction",
    "pullRequests.setThreadResolution",
    "pullRequests.requestReviewers",
    "pullRequests.setLabels",
];
const INVALIDATE: &str = "pullRequests.invalidate";
const SET_FILES_VIEWED: &str = "pullRequests.setFilesViewed";
const NOT_CONNECTED: &str = "Not connected";
const MAX_ROUTED_READS: usize = 256;

pub(super) fn routes(tag: &str) -> bool {
    tag == INVALIDATE || READS.contains(&tag) || WRITES.contains(&tag)
}

fn is_read(tag: &str) -> bool {
    READS.contains(&tag)
}

fn is_write(tag: &str) -> bool {
    WRITES.contains(&tag)
}

/// `Schema.is(PullRequestRef)`.
fn is_ref(input: &Value) -> bool {
    let text = |key: &str| input.get(key).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    let optional_text = |key: &str| input.get(key).is_none_or(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()));
    text("projectId")
        && text("repository")
        && input.get("number").and_then(Value::as_u64).is_some_and(|n| n > 0)
        && optional_text("host")
        && optional_text("expectedAccountId")
        && input.get("allowStale").is_none_or(Value::is_boolean)
}

/// `Schema.is(PullRequestInvalidateInput)`.
fn is_invalidation(input: &Value) -> bool {
    input.is_object()
        && input.get("reference").is_none_or(is_ref)
        && input.get("filesViewedOnly").is_none_or(Value::is_boolean)
}

/// The reply has a pull request's state the origin should hear about.
fn has_state(result: &Value) -> bool {
    matches!(result.get("state").and_then(Value::as_str), Some("open" | "closed" | "merged"))
        && result.get("isDraft").is_none_or(Value::is_boolean)
}

fn lower(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_lowercase)
}

/// `matchesReference`: the same pull request, on the filter's host when it names one.
fn matches_reference(reference: &Value, filter: &Value) -> bool {
    reference.get("projectId") == filter.get("projectId")
        && lower(reference, "repository") == lower(filter, "repository")
        && reference.get("number") == filter.get("number")
        && (filter.get("host").is_none() || lower(reference, "host") == lower(filter, "host"))
}

/// `rejectedBeforeDispatch`: the request never reached a server that could have acted on it.
fn rejected_before_dispatch(error: &str) -> bool {
    error == NOT_CONNECTED
        || error == t("The environment was removed.")
        || error == t("The environment did not respond to the PR request.")
        || (error.contains("PullRequestOperationError") && error.contains("\"operation\":\"routeIdentity\""))
}

/// What the router asks of one environment: a unary call on its live session.
pub(crate) trait Transport: Send + Sync + 'static {
    fn request(&self, env: &EnvId, tag: &'static str, payload: Value) -> BoxFuture<'static, Result<Value, String>>;
}

type Answer = Shared<BoxFuture<'static, Result<Value, String>>>;
type Probe = Shared<BoxFuture<'static, Option<Value>>>;

#[derive(Clone, Copy)]
struct Live {
    /// Which session this is, so a probe on a replaced socket is never shared with its successor.
    session: u64,
    pull_request_checks: bool,
}

struct RoutedRead {
    origin: EnvId,
    reference: Value,
    targets: Vec<EnvId>,
}

#[derive(Default)]
pub(crate) struct Router {
    /// The environments that may take part, in catalog order: switched on and supported.
    trust: RwLock<Vec<(EnvId, Trust)>>,
    live: Mutex<HashMap<EnvId, Live>>,
    sessions: AtomicU64,
    /// Which environments answered routed reads of each pull request, so a write elsewhere
    /// invalidates them.
    used: Mutex<Vec<(String, RoutedRead)>>,
    probes: Mutex<HashMap<String, Probe>>,
}

fn with_timeout<T: Send + 'static>(
    duration: Duration,
    future: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
    timeout: impl FnOnce() -> String + Send + 'static,
) -> BoxFuture<'static, Result<T, String>> {
    async move {
        match tokio::time::timeout(duration, future).await {
            Ok(result) => result,
            Err(_) => Err(timeout()),
        }
    }
    .boxed()
}

fn read_timeout(future: BoxFuture<'static, Result<Value, String>>) -> BoxFuture<'static, Result<Value, String>> {
    with_timeout(Duration::from_secs(30), future, || {
        t("The environment did not respond to the PR request.")
    })
}

impl Router {
    pub(super) fn set_trust(&self, trust: Vec<(EnvId, Trust)>) {
        *self.trust.write().unwrap_or_else(|e| e.into_inner()) = trust;
    }

    /// A session came up: its first config says whether it can read checks.
    pub(super) fn session_up(&self, env: &EnvId, snapshot: &Value) {
        let session = self.sessions.fetch_add(1, Ordering::Relaxed) + 1;
        let pull_request_checks = snapshot
            .pointer("/config/environment/capabilities/pullRequestChecks")
            .and_then(Value::as_bool)
            == Some(true);
        self.live.lock().unwrap_or_else(|e| e.into_inner()).insert(
            env.clone(),
            Live {
                session,
                pull_request_checks,
            },
        );
    }

    pub(super) fn session_down(&self, env: &EnvId) {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).remove(env);
    }

    pub(super) fn live_envs(&self) -> Vec<EnvId> {
        let mut envs: Vec<EnvId> = self.live.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
        envs.sort();
        envs
    }

    fn live(&self, env: &EnvId) -> Option<Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).get(env).copied()
    }

    fn trust_of(&self, env: &EnvId) -> Option<Trust> {
        self.trust
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(id, _)| id == env)
            .map(|(_, trust)| *trust)
    }

    /// Whether a call from `origin` needs the router at all: it trusts someone, or routed reads
    /// it made earlier still need invalidating.
    pub(super) fn engaged(&self, origin: &EnvId) -> bool {
        self.trust_of(origin).is_some_and(|t| t.permission != Permission::Off)
            || self
                .used
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|(_, read)| read.origin == *origin)
    }

    /// `routingAllowed`: both ends switched on, supported and trusted this far.
    fn allowed(&self, origin: &EnvId, destination: &EnvId, write: bool) -> bool {
        let (Some(source), Some(target)) = (self.trust_of(origin), self.trust_of(destination)) else {
            return false;
        };
        if write {
            source.permission == Permission::ReadWrite && target.permission == Permission::ReadWrite
        } else {
            source.permission != Permission::Off && target.permission != Permission::Off
        }
    }

    /// `shareMetadataRead`: concurrent reads on one session share one probe.
    fn shared_probe(
        self: &Arc<Self>,
        env: &EnvId,
        key: String,
        probe: BoxFuture<'static, Option<Value>>,
    ) -> BoxFuture<'static, Option<Value>> {
        let Some(live) = self.live(env) else {
            return probe;
        };
        let key = format!("{}\u{0}{}\u{0}{key}", env, live.session);
        let mut probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = probes.get(&key) {
            return existing.clone().boxed();
        }
        let router = Arc::downgrade(self);
        let done = key.clone();
        let shared = async move {
            let result = probe.await;
            if let Some(router) = router.upgrade() {
                router.probes.lock().unwrap_or_else(|e| e.into_inner()).remove(&done);
            }
            result
        }
        .boxed()
        .shared();
        probes.insert(key, shared.clone());
        shared.boxed()
    }

    /// `PullRequestRouting.readOrWrite`.
    pub(crate) async fn route(
        self: Arc<Self>,
        transport: Arc<dyn Transport>,
        origin: EnvId,
        tag: &'static str,
        input: Value,
    ) -> Result<Value, String> {
        if !is_read(tag) || !is_ref(&input) {
            return self.routed(&transport, &origin, tag, input, None).await;
        }
        let others = self
            .trust
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, _)| id.clone())
            .filter(|id| *id != origin)
            .collect::<Vec<_>>();
        if !others.iter().any(|id| self.allowed(&origin, id, false)) {
            return transport.request(&origin, tag, input).await;
        }
        let mut strict = input.clone();
        strict["allowStale"] = Value::Bool(false);
        let source: Answer = read_timeout(transport.request(&origin, tag, strict.clone())).shared();
        let local = self.trust_of(&origin).is_some_and(|t| t.local);
        let result = if local {
            match source.clone().await {
                Ok(value) => Ok(value),
                Err(_) => self.routed(&transport, &origin, tag, strict, Some(source)).await,
            }
        } else {
            self.routed(&transport, &origin, tag, strict, Some(source)).await
        };
        match result {
            Err(_)
                if input.get("allowStale") != Some(&Value::Bool(false))
                    && matches!(tag, "pullRequests.summary" | "pullRequests.detail") =>
            {
                transport.request(&origin, tag, input).await
            }
            other => other,
        }
    }

    /// `PullRequestRouting.request`.
    async fn routed(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
        origin: &EnvId,
        tag: &'static str,
        input: Value,
        source_read: Option<Answer>,
    ) -> Result<Value, String> {
        if tag == INVALIDATE && is_invalidation(&input) {
            return self.invalidate(transport, origin, input).await;
        }
        if (!is_read(tag) && !is_write(tag)) || !is_ref(&input) {
            return transport.request(origin, tag, input).await;
        }
        let write = is_write(tag);
        let reference = input.clone();
        let source = source_read
            .clone()
            .unwrap_or_else(|| transport.request(origin, tag, input.clone()).shared());
        let alternatives = self.alternatives(origin, tag, write);
        if alternatives.is_empty() {
            return self.finish(transport, origin, tag, &reference, source.boxed()).await;
        }
        let probe = {
            let request = transport.request(origin, "pullRequests.routing", reference.clone());
            async move {
                tokio::time::timeout(Duration::from_secs(2), request)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .filter(|identity| identity.get("host").and_then(Value::as_str).is_some())
            }
            .boxed()
        };
        let identity = if is_read(tag) {
            let key = json!([
                reference.get("projectId"),
                lower(&reference, "host"),
                lower(&reference, "repository"),
            ])
            .to_string();
            self.shared_probe(origin, key, probe).await
        } else {
            probe.await
        };
        // The source server answers only for a host whose account it can verify.
        let Some(identity) = identity else {
            return self.finish(transport, origin, tag, &reference, source.boxed()).await;
        };
        let host = identity.get("host").and_then(Value::as_str).unwrap_or_default().to_owned();
        let mut routed_input = input.clone();
        routed_input["host"] = Value::String(host.clone());
        if let Some(account) = identity.get("accountId") {
            routed_input["expectedAccountId"] = account.clone();
        }
        let guarded_source = source_read.unwrap_or_else(|| {
            transport
                .request(origin, tag, routed_input.clone())
                .shared()
        });
        let source_local = self.trust_of(origin).is_some_and(|t| t.local);
        let mut candidates = Vec::new();
        if source_local && write {
            candidates.push(origin.clone());
        }
        candidates.extend(alternatives.iter().filter(|(_, local)| *local).map(|(id, _)| id.clone()));
        if !source_local && write {
            candidates.push(origin.clone());
        }
        candidates.extend(alternatives.iter().filter(|(_, local)| !*local).map(|(id, _)| id.clone()));
        if is_read(tag) {
            candidates.push(origin.clone());
        }
        let ref_key = json!([
            origin.as_str(),
            reference.get("projectId"),
            lower(&reference, "host"),
            lower(&reference, "repository"),
            reference.get("number").map(|n| n.to_string()),
        ])
        .to_string();
        let mut recorded_reference = reference.clone();
        recorded_reference["host"] = Value::String(host.clone());
        let visit = async {
            let mut index = 0;
            loop {
                let Some(id) = candidates.get(index).cloned() else {
                    return guarded_source.clone().await;
                };
                index += 1;
                if id != *origin {
                    if !self.allowed(origin, &id, write) || !self.same_identity(transport, &id, &identity, &host, tag).await {
                        continue;
                    }
                    if !self.allowed(origin, &id, write) {
                        continue;
                    }
                }
                let operation = if id == *origin {
                    guarded_source.clone().boxed()
                } else {
                    let request = transport.request(&id, tag, routed_input.clone());
                    async move {
                        request.await.map_err(|error| {
                            if error == NOT_CONNECTED {
                                t("The environment was removed.")
                            } else {
                                error
                            }
                        })
                    }
                    .boxed()
                };
                let operation = if is_read(tag) { read_timeout(operation) } else { operation };
                match operation.await {
                    Ok(result) => {
                        if id != *origin && has_state(&result) {
                            self.report_state(transport, origin, &reference, &result);
                        }
                        self.record(&ref_key, origin, &recorded_reference, &id);
                        return Ok(self.adopt(result, tag, &reference, &identity));
                    }
                    Err(error)
                        if (is_read(tag) || rejected_before_dispatch(&error)) && index < candidates.len() =>
                    {
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        self.finish(transport, origin, tag, &reference, visit.boxed()).await
    }

    /// The other environments that could answer, local ones flagged.
    fn alternatives(&self, origin: &EnvId, tag: &str, write: bool) -> Vec<(EnvId, bool)> {
        let trust = self.trust.read().unwrap_or_else(|e| e.into_inner()).clone();
        trust
            .into_iter()
            .filter(|(id, _)| id != origin && self.allowed(origin, id, write))
            .filter_map(|(id, trust)| {
                let live = self.live(&id)?;
                (tag != "pullRequests.checks" || live.pull_request_checks).then_some((id, trust.local))
            })
            .collect()
    }

    /// An older server would discard `expectedAccountId`, so an alternate must first show it
    /// implements the guard, and signs in to the same host as the same account.
    async fn same_identity(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
        env: &EnvId,
        identity: &Value,
        host: &str,
        tag: &str,
    ) -> bool {
        let request = transport.request(env, "pullRequests.routingIdentity", json!({ "host": host }));
        let probe = async move {
            tokio::time::timeout(Duration::from_secs(2), request)
                .await
                .ok()
                .and_then(Result::ok)
        }
        .boxed();
        let probe = if is_read(tag) {
            self.shared_probe(env, host.to_lowercase(), probe)
        } else {
            probe
        };
        let Ok(Some(alternate)) = tokio::time::timeout(Duration::from_secs(2), probe).await else {
            return false;
        };
        alternate.get("provider") == identity.get("provider")
            && lower(&alternate, "host") == Some(host.to_lowercase())
            && alternate.get("accountId") == identity.get("accountId")
    }

    /// The answer as the origin would give it: its own project, and for a detail read its title
    /// and folder.
    fn adopt(&self, mut result: Value, tag: &str, reference: &Value, identity: &Value) -> Value {
        if let Some(object) = result.as_object_mut()
            && object.contains_key("projectId")
        {
            object.insert("projectId".into(), reference.get("projectId").cloned().unwrap_or(Value::Null));
            if tag == "pullRequests.detail" {
                for key in ["projectTitle", "workspaceRoot"] {
                    object.insert(key.into(), identity.get(key).cloned().unwrap_or(Value::Null));
                }
            }
        }
        result
    }

    fn record(&self, ref_key: &str, origin: &EnvId, reference: &Value, target: &EnvId) {
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, read)) = used.iter_mut().find(|(key, _)| key == ref_key) {
            if !read.targets.contains(target) {
                read.targets.push(target.clone());
            }
            return;
        }
        if used.len() >= MAX_ROUTED_READS {
            used.remove(0);
        }
        used.push((
            ref_key.to_owned(),
            RoutedRead {
                origin: origin.clone(),
                reference: reference.clone(),
                targets: vec![target.clone()],
            },
        ));
    }

    /// `reportState`: a routed read never reaches the origin, which owns the threads linked to
    /// this pull request, so it hears which state the read saw.
    fn report_state(&self, transport: &Arc<dyn Transport>, origin: &EnvId, reference: &Value, status: &Value) {
        let mut reference = reference.clone();
        if let Some(object) = reference.as_object_mut() {
            object.remove("allowStale");
            object.remove("expectedAccountId");
        }
        let mut input = json!({ "reference": reference, "state": status.get("state") });
        if let Some(draft) = status.get("isDraft") {
            input["isDraft"] = draft.clone();
        }
        let request = transport.request(origin, "pullRequests.reportState", input);
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(5), request).await;
        });
    }

    /// Writes invalidate the readers that served routed reads of the same pull request; a
    /// viewed-files batch does so even when it failed, since it may have applied some paths.
    async fn finish(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
        origin: &EnvId,
        tag: &'static str,
        reference: &Value,
        operation: BoxFuture<'_, Result<Value, String>>,
    ) -> Result<Value, String> {
        let result = operation.await;
        if is_write(tag) && (result.is_ok() || tag == SET_FILES_VIEWED) {
            self.invalidate_readers(transport, origin, tag, reference).await;
        }
        result
    }

    async fn invalidate_readers(&self, transport: &Arc<dyn Transport>, origin: &EnvId, tag: &str, reference: &Value) {
        let mut targets: Vec<(EnvId, Vec<Value>)> = vec![(origin.clone(), vec![reference.clone()])];
        {
            let used = self.used.lock().unwrap_or_else(|e| e.into_inner());
            if used.is_empty() {
                return;
            }
            for (_, read) in used.iter() {
                if read.origin != *origin || !matches_reference(&read.reference, reference) {
                    continue;
                }
                for target in read.targets.iter().chain(std::iter::once(origin)) {
                    let at = match targets.iter().position(|(id, _)| id == target) {
                        Some(at) => at,
                        None => {
                            targets.push((target.clone(), Vec::new()));
                            targets.len() - 1
                        }
                    };
                    let refs = &mut targets[at].1;
                    if !refs.iter().any(|r| r.get("host") == read.reference.get("host")) {
                        refs.push(read.reference.clone());
                    }
                }
            }
        }
        let viewed = tag == SET_FILES_VIEWED;
        let jobs = targets.into_iter().map(|(target, refs)| {
            let mut inputs: Vec<Value> = refs
                .into_iter()
                .map(|reference| {
                    let mut input = json!({ "reference": reference });
                    if viewed {
                        input["filesViewedOnly"] = Value::Bool(true);
                    }
                    input
                })
                .collect();
            if !viewed {
                inputs.push(json!({}));
            }
            self.invalidate_target(transport, origin, target, inputs)
        });
        futures_util::future::join_all(jobs).await;
    }

    /// `invalidateTarget`: a stalled reader must not delay the write's answer.
    fn invalidate_target(
        &self,
        transport: &Arc<dyn Transport>,
        origin: &EnvId,
        target: EnvId,
        inputs: Vec<Value>,
    ) -> BoxFuture<'static, ()> {
        if target != *origin && !self.allowed(origin, &target, false) {
            return async {}.boxed();
        }
        let requests: Vec<_> = inputs
            .into_iter()
            .map(|input| transport.request(&target, INVALIDATE, input))
            .collect();
        async move {
            futures_util::future::join_all(
                requests
                    .into_iter()
                    .map(|request| tokio::time::timeout(Duration::from_secs(1), request)),
            )
            .await;
        }
        .boxed()
    }

    /// An explicit refresh also refreshes the environments that answered the origin's reads.
    async fn invalidate(&self, transport: &Arc<dyn Transport>, origin: &EnvId, input: Value) -> Result<Value, String> {
        let result = transport.request(origin, INVALIDATE, input.clone()).await?;
        let filter = input.get("reference").cloned();
        let mut targets: Vec<(EnvId, Value)> = Vec::new();
        {
            let used = self.used.lock().unwrap_or_else(|e| e.into_inner());
            for (_, read) in used.iter() {
                if read.origin != *origin || filter.as_ref().is_some_and(|f| !matches_reference(&read.reference, f)) {
                    continue;
                }
                let mut set = |target: &EnvId| match targets.iter_mut().find(|(id, _)| id == target) {
                    Some((_, reference)) => *reference = read.reference.clone(),
                    None => targets.push((target.clone(), read.reference.clone())),
                };
                for target in &read.targets {
                    set(target);
                }
                if filter.is_some() {
                    set(origin);
                }
            }
        }
        let jobs = targets.into_iter().map(|(target, reference)| {
            let mut forwarded = input.clone();
            if filter.is_some() {
                forwarded["reference"] = reference;
            }
            self.invalidate_target(transport, origin, target, vec![forwarded])
        });
        futures_util::future::join_all(jobs).await;
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
