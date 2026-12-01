//! Owns the connections to every environment on one tokio runtime and talks to the UI over
//! runtime-agnostic channels. Like `packages/client-runtime/src/connection/supervisor.ts` each
//! environment has one owner of its reconnects; like `DesktopBackendRecovery.ts` the primary
//! restarts the bundled server when it exits.
//!
//! Commands reach an environment by what they name: a payload's thread or project belongs to
//! the environment that listed it, anything else goes to the environment the routed view shows.
//! With one environment there is nothing to decide.

use crate::environment::catalog::{DpopCredential, SavedEnvironment, SavedRoute};
use crate::environment::connect::{Connect, authorize, dpop};
use crate::environment::routes::ReportedEndpoint;
use crate::environment::{EnvId, Failure, Hop, Reason, SupervisorPhase, SupervisorState};
use crate::rpc::{RpcClient, StreamEvent};
use crate::{auth, backend};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::task::JoinHandle;

pub type Reply = async_channel::Sender<Result<Value, String>>;

/// A `Command::Raw` failure: the HTTP status (0 without a response) and the JSON body.
pub type RawReply = async_channel::Sender<Result<Value, (u16, Value)>>;

pub enum RawBody {
    None,
    Json(Value),
    Bytes(Vec<u8>),
}

/// `ORCHESTRATION_PROTOCOL_HEADER` and `ORCHESTRATION_PROTOCOL_VERSION_TEXT`.
const ORCHESTRATION_PROTOCOL_HEADER: &str = "x-t3-orchestration-protocol";
const ORCHESTRATION_PROTOCOL_VERSION: &str = "2";

/// The input `EnvironmentThreadState` subscribes a thread with: a bounded window of the latest
/// turns in the compact forms the web decodes, then its events. `after` resumes a projection
/// this client still holds.
pub fn thread_subscription(thread_id: &str, after: Option<u64>) -> Value {
    let mut input = json!({
        "threadId": thread_id,
        "requestCompletionMarker": true,
        "acceptBoundedSnapshot": true,
        "acceptDeferredWork": true,
        "acceptCompactTurnItems": true,
        "acceptCompactIds": true,
        "acceptDedupedBodies": true,
    });
    if let Some(after) = after {
        input["afterSequence"] = after.into();
    }
    input
}

/// How far a thread stream got, so the next session resumes it from there.
#[derive(Clone, Default)]
struct ThreadCursor(Arc<std::sync::Mutex<Option<u64>>>);

impl ThreadCursor {
    fn get(&self) -> Option<u64> {
        *self.0.lock().unwrap()
    }

    fn track(&self, item: &Value) {
        let sequence = match item.get("kind").and_then(Value::as_str) {
            Some("snapshot") => item.get("snapshotSequence").and_then(Value::as_u64),
            Some("event") => item.get("sequence").and_then(Value::as_u64),
            _ => None,
        };
        if let Some(sequence) = sequence {
            let mut held = self.0.lock().unwrap();
            // A snapshot can move a resumed stream back; events only move it forward.
            if item.get("kind").and_then(Value::as_str) == Some("snapshot") || held.is_none_or(|h| sequence > h) {
                *held = Some(sequence);
            }
        }
    }
}

const SUBSCRIBE_THREAD: &str = "orchestration.subscribeThread";

pub enum Command {
    /// A unary RPC. The reply channel, when given, receives the result.
    Call {
        tag: &'static str,
        payload: Value,
        reply: Option<Reply>,
    },
    OpenThread(String),
    CloseThread,
    /// A named stream that survives reconnects; its items arrive as `Event::Stream`.
    Subscribe {
        key: String,
        tag: &'static str,
        payload: Value,
    },
    Unsubscribe(String),
    /// A streaming RPC that ends with its result, such as `git.runStackedAction`. Unlike
    /// `Subscribe` it is not resumed after a reconnect.
    Stream {
        tag: &'static str,
        payload: Value,
        items: async_channel::Sender<StreamItem>,
    },
    /// POSTs `body` to a server-relative URL, such as a signed attachment upload.
    Upload {
        url: String,
        content_type: String,
        body: Vec<u8>,
        reply: Reply,
    },
    /// An authenticated request to a server-relative route, such as the access routes under
    /// `/api/auth`. The reply receives the JSON body, or the server's error message.
    Http {
        method: &'static str,
        path: String,
        body: Option<Value>,
        timeout: Duration,
        /// Sent beside the credential, such as the orchestration protocol version.
        headers: Vec<(&'static str, &'static str)>,
        reply: Reply,
    },
    /// An authenticated request whose failure keeps its status and body, such as dictated audio
    /// (`/api/voice/transcribe`); it never follows a redirect.
    Raw {
        method: &'static str,
        path: String,
        body: RawBody,
        timeout: Duration,
        reply: RawReply,
    },
    /// The environment's HTTP origin, for a socket of the caller's own (`/ws/voice`).
    Origin(async_channel::Sender<String>),
    /// `retryNow`: a backing-off or blocked environment tries again at once.
    Retry,
    /// The saved routes changed (added, removed, reordered); the next attempt uses these.
    Routes(Vec<SavedRoute>),
    /// Stops the bundled server and starts it again, with the network access saved since
    /// (`setServerExposureMode`'s relaunch). Only the primary takes it.
    RestartServer,
    Shutdown(std::sync::mpsc::Sender<()>),
}

/// One item of a `Command::Stream`, then how it ended.
pub enum StreamItem {
    Item(Value),
    End(Result<(), String>),
}

pub enum Event {
    Status(String),
    Connected,
    Disconnected(String),
    /// The environment's supervisor state, for its status, the map and the banners.
    State(SupervisorState),
    /// What a remote environment said about itself before this client sent its credential.
    Descriptor(Value),
    Config(Value),
    Shell(Value),
    Thread { thread_id: String, item: Value },
    Stream { key: String, item: Value },
    Error(String),
    /// The addresses a remote server reported (`config.directEndpoints`) while connected over
    /// `route`, for `mergeLearnedRoutes`.
    DirectEndpoints {
        route: String,
        reported: Vec<ReportedEndpoint>,
    },
    /// A direct route's key-bound credential, renewed with its host.
    RouteCredential {
        route: String,
        credential: DpopCredential,
    },
    /// The token an SSH route paired with, which later connects reuse.
    SshCredential { route: String, token: String },
}

pub type Events = async_channel::Sender<(EnvId, Event)>;

/// Which environment's channel a command takes.
#[derive(Default)]
struct Routing {
    envs: HashMap<EnvId, async_channel::Sender<Command>>,
    /// Threads and projects of every environment but `default`, by id.
    owners: HashMap<String, EnvId>,
    /// The environment the routed thread or draft is on, when it is not `default`.
    view: Option<EnvId>,
    default: EnvId,
}

const OWNER_KEYS: [&str; 4] = ["threadId", "projectId", "parentThreadId", "sourceThreadId"];

impl Routing {
    fn owner(&self, payload: &Value) -> Option<&EnvId> {
        let mut named = false;
        // A pull request refresh names its project inside the reference.
        let nested = payload.get("reference").filter(|r| r.is_object());
        for key in OWNER_KEYS {
            if let Some(id) = payload
                .get(key)
                .or_else(|| nested.and_then(|r| r.get(key)))
                .and_then(Value::as_str)
            {
                if let Some(env) = self.owners.get(id) {
                    return Some(env);
                }
                named = true;
            }
        }
        // A payload that names only rows no other environment listed is the default's.
        named.then_some(&self.default)
    }

    fn resolve(&self, payload: Option<&Value>) -> EnvId {
        payload
            .and_then(|p| self.owner(p))
            .or(self.view.as_ref())
            .unwrap_or(&self.default)
            .clone()
    }
}

#[derive(Clone)]
pub struct ClientHandle {
    /// The primary's channel. `Shutdown` there stops the bundled server.
    pub commands: async_channel::Sender<Command>,
    pub events: async_channel::Receiver<(EnvId, Event)>,
    events_tx: Events,
    runtime: tokio::runtime::Handle,
    routing: Arc<RwLock<Routing>>,
    http: reqwest::Client,
    /// Set by `on`: this handle talks to that environment whatever its payloads name.
    pinned: Option<EnvId>,
    /// False for a test client: environments register without being dialled.
    live: bool,
    /// T3 Connect on this device: the sign-in and the key relay routes are authorized with.
    connect: Arc<Connect>,
    /// Pull request reads and actions another trusted environment may answer.
    pr: Arc<pr_routing::Router>,
}

/// The router's way to one environment: a unary call on its channel, looked up when sent.
struct Channels(Arc<RwLock<Routing>>);

impl pr_routing::Transport for Channels {
    fn request(
        &self,
        env: &EnvId,
        tag: &'static str,
        payload: Value,
    ) -> futures_util::future::BoxFuture<'static, Result<Value, String>> {
        let (routing, env) = (self.0.clone(), env.clone());
        Box::pin(async move {
            let sender = routing.read().unwrap_or_else(|e| e.into_inner()).envs.get(&env).cloned();
            let Some(sender) = sender else {
                return Err(crate::i18n::t("The environment was removed."));
            };
            let (reply, result) = async_channel::bounded(1);
            let call = Command::Call {
                tag,
                payload,
                reply: Some(reply),
            };
            if sender.send(call).await.is_err() {
                return Err("Not connected".into());
            }
            result.recv().await.unwrap_or_else(|_| Err("Not connected".into()))
        })
    }
}

impl ClientHandle {
    /// A handle whose commands all go to `env`.
    pub fn on(&self, env: &EnvId) -> ClientHandle {
        ClientHandle {
            pinned: Some(env.clone()),
            ..self.clone()
        }
    }

    /// Whether this handle speaks to one environment only (`on`).
    pub fn is_pinned(&self) -> bool {
        self.pinned.is_some()
    }

    /// The environments with a live session now.
    pub fn live_envs(&self) -> Vec<EnvId> {
        self.pr.live_envs()
    }

    /// The environment a command with `payload` goes to.
    pub fn route(&self, payload: Option<&Value>) -> EnvId {
        if let Some(env) = &self.pinned {
            return env.clone();
        }
        let routing = self.routing.read().unwrap();
        if routing.envs.len() <= 1 && routing.owners.is_empty() {
            return routing.default.clone();
        }
        routing.resolve(payload)
    }

    fn send(&self, payload: Option<&Value>, command: Command) {
        let routing = self.routing.read().unwrap();
        let sender = match &self.pinned {
            Some(env) => routing.envs.get(env),
            // One environment: no lookup, as before there were several.
            None if routing.envs.len() <= 1 && routing.owners.is_empty() => routing.envs.values().next(),
            None => {
                let env = routing.resolve(payload);
                routing.envs.get(&env)
            }
        };
        match sender {
            Some(sender) => {
                let _ = sender.try_send(command);
            }
            None => refuse(command),
        }
    }

    /// A launch names its project and the new thread's id: the thread is the project's
    /// environment's before that environment's shell lists it.
    fn adopt(&self, payload: &Value) {
        let Some(thread_id) = payload.get("threadId").and_then(Value::as_str) else {
            return;
        };
        let env = {
            let routing = self.routing.read().unwrap();
            if routing.envs.len() <= 1 || routing.owners.contains_key(thread_id) {
                return;
            }
            let Some(env) = payload
                .get("projectId")
                .and_then(Value::as_str)
                .and_then(|id| routing.owners.get(id))
            else {
                return;
            };
            env.clone()
        };
        self.routing
            .write()
            .unwrap()
            .owners
            .insert(thread_id.to_owned(), env);
    }

    pub fn call(&self, tag: &'static str, payload: Value) {
        self.adopt(&payload);
        let route = payload.clone();
        self.send(
            Some(&route),
            Command::Call {
                tag,
                payload,
                reply: None,
            },
        );
    }

    pub fn call_with_reply(
        &self,
        tag: &'static str,
        payload: Value,
    ) -> async_channel::Receiver<Result<Value, String>> {
        self.adopt(&payload);
        let (reply, result) = async_channel::bounded(1);
        if pr_routing::routes(tag) {
            let origin = self.route(Some(&payload));
            if self.pr.engaged(&origin) {
                let (router, channels) = (self.pr.clone(), Arc::new(Channels(self.routing.clone())));
                self.runtime.spawn(async move {
                    let _ = reply.send(router.route(channels, origin, tag, payload).await).await;
                });
                return result;
            }
        }
        let route = payload.clone();
        self.send(
            Some(&route),
            Command::Call {
                tag,
                payload,
                reply: Some(reply),
            },
        );
        result
    }

    pub fn subscribe(&self, key: impl Into<String>, tag: &'static str, payload: Value) {
        let route = payload.clone();
        self.send(
            Some(&route),
            Command::Subscribe {
                key: key.into(),
                tag,
                payload,
            },
        );
    }

    pub fn stream(&self, tag: &'static str, payload: Value) -> async_channel::Receiver<StreamItem> {
        let (items, receiver) = async_channel::unbounded();
        let route = payload.clone();
        self.send(
            Some(&route),
            Command::Stream {
                tag,
                payload,
                items,
            },
        );
        receiver
    }

    /// Ends a named stream wherever it runs; keys are unique across environments.
    pub fn unsubscribe(&self, key: impl Into<String>) {
        let key = key.into();
        if let Some(env) = &self.pinned {
            if let Some(sender) = self.routing.read().unwrap().envs.get(env) {
                let _ = sender.try_send(Command::Unsubscribe(key));
            }
            return;
        }
        for sender in self.routing.read().unwrap().envs.values() {
            let _ = sender.try_send(Command::Unsubscribe(key.clone()));
        }
    }

    pub fn dispatch(&self, command: Value) {
        self.call("orchestration.dispatchCommand", command);
    }

    /// Opens `thread_id`'s stream on its environment and closes the one open elsewhere.
    pub fn open_thread(&self, thread_id: Option<&str>) {
        let target = thread_id.map(|id| self.route(Some(&json!({ "threadId": id }))));
        for (env, sender) in self.routing.read().unwrap().envs.iter() {
            let command = match (thread_id, &target) {
                (Some(id), Some(target)) if target == env => Command::OpenThread(id.to_owned()),
                _ => Command::CloseThread,
            };
            let _ = sender.try_send(command);
        }
    }

    /// A long-running JSON POST, such as a pull request's whole diff.
    pub fn post(&self, path: &'static str, body: Value) -> async_channel::Receiver<Result<Value, String>> {
        self.request("POST", path.into(), Some(body), Duration::from_secs(2 * 60))
    }

    /// An authenticated request that may take `timeout`, such as T3 Connect's link steps.
    pub fn http_with_timeout(
        &self,
        method: &'static str,
        path: impl Into<String>,
        body: Option<Value>,
        timeout: Duration,
    ) -> async_channel::Receiver<Result<Value, String>> {
        self.request(method, path.into(), body, timeout)
    }

    pub fn http(
        &self,
        method: &'static str,
        path: impl Into<String>,
        body: Option<Value>,
    ) -> async_channel::Receiver<Result<Value, String>> {
        // `ACCESS_REQUEST_TIMEOUT_MS` in `client-runtime/src/state/auth.ts`.
        self.request(method, path.into(), body, Duration::from_secs(8))
    }

    fn request(
        &self,
        method: &'static str,
        path: String,
        body: Option<Value>,
        timeout: Duration,
    ) -> async_channel::Receiver<Result<Value, String>> {
        let (reply, result) = async_channel::bounded(1);
        let route = body.clone();
        self.send(
            route.as_ref(),
            Command::Http {
                method,
                path,
                body,
                timeout,
                headers: Vec::new(),
                reply,
            },
        );
        result
    }

    /// `fetchEnvironmentThreadHistoryPage`: one page of older history, from the environment
    /// that holds the thread.
    pub fn thread_history_page(
        &self,
        thread_id: &str,
        query: &crate::model::history::PageQuery,
    ) -> async_channel::Receiver<Result<Value, String>> {
        let (reply, result) = async_channel::bounded(1);
        self.send(
            Some(&json!({ "threadId": thread_id })),
            Command::Http {
                method: "GET",
                path: query.path(thread_id),
                body: None,
                // `DEFAULT_THREAD_HISTORY_TIMEOUT_MS`.
                timeout: Duration::from_secs(6),
                headers: vec![(ORCHESTRATION_PROTOCOL_HEADER, ORCHESTRATION_PROTOCOL_VERSION)],
                reply,
            },
        );
        result
    }

    pub fn upload(
        &self,
        url: String,
        content_type: String,
        body: Vec<u8>,
    ) -> async_channel::Receiver<Result<Value, String>> {
        let (reply, result) = async_channel::bounded(1);
        self.send(
            None,
            Command::Upload {
                url,
                content_type,
                body,
                reply,
            },
        );
        result
    }

    pub fn raw(
        &self,
        method: &'static str,
        path: impl Into<String>,
        body: RawBody,
        timeout: Duration,
    ) -> async_channel::Receiver<Result<Value, (u16, Value)>> {
        let (reply, result) = async_channel::bounded(1);
        let path = path.into();
        self.send(None, Command::Raw { method, path, body, timeout, reply });
        result
    }

    pub fn origin(&self) -> async_channel::Receiver<String> {
        let (reply, result) = async_channel::bounded(1);
        self.send(None, Command::Origin(reply));
        result
    }

    // Environment registry.

    /// Starts supervising a saved remote environment.
    pub fn connect(&self, saved: &SavedEnvironment) {
        let env = EnvId::new(&saved.environment_id);
        let (commands, receiver) = async_channel::unbounded();
        let previous = self
            .routing
            .write()
            .unwrap()
            .envs
            .insert(env.clone(), commands);
        if previous.is_some() {
            // The old supervisor ends when its channel closes.
            drop(previous);
        }
        if !self.live {
            return;
        }
        let events = Emitter {
            env: env.clone(),
            tx: self.events_tx.clone(),
            router: self.pr.clone(),
        };
        let context = remote::Context {
            env,
            label: saved.label.clone(),
            http: self.http.clone(),
            connect: self.connect.clone(),
            events,
        };
        self.runtime
            .spawn(remote::supervise(context, saved.routes.clone(), receiver));
    }

    /// Pull request sharing as this device trusts each usable environment.
    pub fn set_pull_request_routing(&self, trust: Vec<(EnvId, crate::environment::pr_routing::Trust)>) {
        self.pr.set_trust(trust);
    }

    /// T3 Connect on this device.
    pub fn connect_state(&self) -> Arc<Connect> {
        self.connect.clone()
    }

    /// Stops supervising `env` (switched off); its socket closes. Its threads stay its own, so
    /// commands for them are refused instead of reaching another machine.
    pub fn disconnect(&self, env: &EnvId) {
        self.pr.session_down(env);
        let mut routing = self.routing.write().unwrap();
        routing.envs.remove(env);
        if routing.view.as_ref() == Some(env) {
            routing.view = None;
        }
    }

    /// Forgets which rows `env` listed, once it is removed.
    /// Restarts the bundled server so it binds as network access now says.
    pub fn restart_server(&self) {
        let _ = self.commands.try_send(Command::RestartServer);
    }

    pub fn forget(&self, env: &EnvId) {
        self.routing
            .write()
            .unwrap()
            .owners
            .retain(|_, owner| owner != env);
    }

    pub fn is_connected(&self, env: &EnvId) -> bool {
        self.routing.read().unwrap().envs.contains_key(env)
    }

    pub fn retry(&self, env: &EnvId) {
        if let Some(sender) = self.routing.read().unwrap().envs.get(env) {
            let _ = sender.try_send(Command::Retry);
        }
    }

    pub fn set_routes(&self, env: &EnvId, routes: Vec<SavedRoute>) {
        if let Some(sender) = self.routing.read().unwrap().envs.get(env) {
            let _ = sender.try_send(Command::Routes(routes));
        }
    }

    /// The environment of what the window routes to, for commands that name no thread.
    pub fn set_view(&self, env: Option<&EnvId>) {
        let mut routing = self.routing.write().unwrap();
        routing.view = env.filter(|env| **env != routing.default).cloned();
    }

    /// Records which environment listed these ids. The default's rows are not recorded.
    pub fn own(&self, env: &EnvId, ids: impl IntoIterator<Item = String>) {
        let mut routing = self.routing.write().unwrap();
        if *env == routing.default {
            return;
        }
        for id in ids {
            routing.owners.insert(id, env.clone());
        }
    }

    pub fn disown(&self, ids: impl IntoIterator<Item = String>) {
        let mut routing = self.routing.write().unwrap();
        for id in ids {
            routing.owners.remove(&id);
        }
    }

    pub fn owner_of(&self, id: &str) -> EnvId {
        let routing = self.routing.read().unwrap();
        routing
            .owners
            .get(id)
            .unwrap_or(&routing.default)
            .clone()
    }

    pub fn http_client(&self) -> reqwest::Client {
        self.http.clone()
    }

    /// Runs `future` on the client's runtime and hands its output to the UI.
    pub fn spawn<T: Send + 'static>(
        &self,
        future: impl std::future::Future<Output = T> + Send + 'static,
    ) -> async_channel::Receiver<T> {
        let (tx, rx) = async_channel::bounded(1);
        self.runtime.spawn(async move {
            let _ = tx.send(future.await).await;
        });
        rx
    }
}

/// A command no environment takes: anything waiting for an answer is told so.
fn refuse(command: Command) {
    match command {
        Command::Call {
            reply: Some(reply), ..
        }
        | Command::Upload { reply, .. }
        | Command::Http { reply, .. } => {
            let _ = reply.try_send(Err("Not connected".into()));
        }
        Command::Stream { items, .. } => {
            let _ = items.try_send(StreamItem::End(Err("Not connected".into())));
        }
        Command::Raw { reply, .. } => {
            let _ = reply.try_send(Err((0, json!({"message": "Not connected"}))));
        }
        Command::Shutdown(done) => {
            let _ = done.send(());
        }
        _ => {}
    }
}

/// Starts the client thread. With `local` false the primary runs no server and takes no
/// commands, and `default` (the first saved environment) is where commands go.
pub fn start_with(local: bool, default: EnvId) -> ClientHandle {
    let (command_tx, command_rx) = async_channel::unbounded();
    let (event_tx, event_rx) = async_channel::unbounded();
    let (runtime_tx, runtime_rx) = std::sync::mpsc::channel();
    let router: Arc<pr_routing::Router> = Arc::default();
    let primary_events = Emitter {
        env: EnvId::primary(),
        tx: event_tx.clone(),
        router: router.clone(),
    };
    std::thread::Builder::new()
        .name("t3-client".into())
        .spawn(move || {
            // The client only shuffles JSON between sockets and the UI; two workers are plenty.
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            let _ = runtime_tx.send(runtime.handle().clone());
            if local {
                runtime.block_on(supervise(command_rx, primary_events));
            } else {
                runtime.block_on(idle_primary(command_rx));
            }
        })
        .expect("client thread");
    let runtime = runtime_rx.recv().expect("client runtime");
    let mut routing = Routing {
        default,
        ..Default::default()
    };
    if local {
        routing.envs.insert(EnvId::primary(), command_tx.clone());
    }
    ClientHandle {
        commands: command_tx,
        events: event_rx,
        events_tx: event_tx,
        runtime,
        routing: Arc::new(RwLock::new(routing)),
        http: server_http(),
        pinned: None,
        live: true,
        connect: Connect::global(),
        pr: router,
    }
}

/// A client whose primary is `commands`, for tests that answer commands themselves.
#[cfg(test)]
pub fn fake(
    commands: async_channel::Sender<Command>,
    events: async_channel::Receiver<(EnvId, Event)>,
) -> ClientHandle {
    let (events_tx, _) = async_channel::unbounded();
    let (runtime_tx, runtime_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let _ = runtime_tx.send(runtime.handle().clone());
        runtime.block_on(std::future::pending::<()>());
    });
    let mut routing = Routing::default();
    routing.envs.insert(EnvId::primary(), commands.clone());
    ClientHandle {
        commands,
        events,
        events_tx,
        runtime: runtime_rx.recv().expect("runtime"),
        routing: Arc::new(RwLock::new(routing)),
        http: server_http(),
        pinned: None,
        live: false,
        connect: Connect::in_memory(crate::environment::connect::config().cloned()),
        pr: Arc::default(),
    }
}

/// `start_with` on a T3 Connect state of the test's own.
#[cfg(test)]
pub fn start_with_connect(local: bool, default: EnvId, connect: Arc<Connect>) -> ClientHandle {
    ClientHandle {
        connect,
        ..start_with(local, default)
    }
}

pub fn start() -> ClientHandle {
    start_with(true, EnvId::primary())
}

/// The primary while the local environment is off: it only answers shutdown.
async fn idle_primary(commands: async_channel::Receiver<Command>) {
    while let Ok(command) = commands.recv().await {
        let shutdown = matches!(command, Command::Shutdown(_));
        refuse(command);
        if shutdown {
            return;
        }
    }
}

/// Sends an environment's events, tagged with it.
#[derive(Clone)]
struct Emitter {
    env: EnvId,
    tx: Events,
    router: Arc<pr_routing::Router>,
}

impl Emitter {
    async fn send(&self, event: Event) -> bool {
        match &event {
            Event::Config(item) if item.get("type").and_then(Value::as_str) == Some("snapshot") => {
                self.router.session_up(&self.env, item);
            }
            Event::State(state) if state.phase != SupervisorPhase::Connected => {
                self.router.session_down(&self.env);
            }
            _ => {}
        }
        self.tx.send((self.env.clone(), event)).await.is_ok()
    }
}

enum SessionEnd {
    Shutdown(std::sync::mpsc::Sender<()>),
    /// A route ahead of the one in use answered; the next attempt prefers it.
    BetterRoute(String),
    /// `Command::RestartServer`.
    Restart,
    SocketClosed,
    ServerExited(String),
    /// The environment was switched off or removed: its channel closed.
    Dropped,
}

enum Wake {
    Elapsed,
    Retry,
    Stop,
    /// `Command::RestartServer` while no session was up.
    Restart,
}

/// How a session's requests are authorized.
#[derive(Clone)]
enum Auth {
    Bearer(String),
    /// A token bound to this device's key; every request carries a proof. Renewal swaps the
    /// token in place, so the live socket and later requests use the new one.
    Dpop {
        key: Arc<dpop::Key>,
        token: Arc<RwLock<String>>,
    },
}

impl Auth {
    fn apply(&self, request: reqwest::RequestBuilder, method: &str, url: &str) -> reqwest::RequestBuilder {
        match self {
            Auth::Bearer(token) => request.bearer_auth(token),
            Auth::Dpop { key, token } => {
                let token = token.read().unwrap_or_else(|e| e.into_inner()).clone();
                authorize::request_headers(key, method, url, &token)
                    .into_iter()
                    .fold(request, |request, (name, value)| request.header(name, value))
            }
        }
    }
}

/// What a session runs against: an address and a credential.
struct Endpoint {
    http_base: String,
    ws_base: String,
    auth: Auth,
    method: &'static str,
    /// The socket URL, already authorized with a ticket (and, for DPoP, its upgrade proof).
    socket_url: Option<String>,
}

/// A socket that is open and has sent its first server config.
struct Opened {
    rpc: RpcClient,
    closed: tokio::sync::oneshot::Receiver<()>,
    config: tokio::sync::mpsc::UnboundedReceiver<StreamEvent>,
    first: Value,
}

/// What a remote session adds to the shared session loop.
type LiveRoutes = (Arc<std::sync::Mutex<Vec<SavedRoute>>>, Arc<tokio::sync::Notify>);

#[derive(Default)]
struct Hooks {
    /// A better route answered: the session ends so the next attempt takes it.
    switch: Option<async_channel::Receiver<String>>,
    /// The routes as they change while connected, and a nudge to check them.
    routes: Option<LiveRoutes>,
    /// Report the server's direct endpoints, learned over this session's route.
    learn: bool,
    refused: Vec<String>,
}

type Streams = HashMap<String, (&'static str, Value)>;

/// What survives a reconnect: the open thread and the named streams.
#[derive(Default)]
struct Durable {
    open_thread: Option<(String, ThreadCursor)>,
    streams: Streams,
    /// Where each `orchestration.subscribeThread` stream in `streams` got to.
    cursors: HashMap<String, ThreadCursor>,
    routes: Option<Vec<SavedRoute>>,
}

/// The primary: restarts the session with capped backoff; the server is restarted only when it
/// exits.
async fn supervise(commands: async_channel::Receiver<Command>, events: Emitter) {
    let http = server_http();
    let mut durable = Durable::default();
    let mut backend: Option<backend::Backend> = None;
    let mut delay = Duration::from_millis(250);
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        let _ = events
            .send(Event::State(SupervisorState {
                phase: SupervisorPhase::Connecting,
                attempt,
                ..Default::default()
            }))
            .await;
        if backend.is_none() {
            let _ = events.send(Event::Status("Starting server…".into())).await;
            match backend::launch(&http).await {
                Ok(started) => backend = Some(started),
                Err(error) => {
                    let _ = events.send(Event::Error(format!("{error:#}"))).await;
                    if !matches!(
                        wait(&commands, Some(delay), &mut durable).await,
                        Wake::Elapsed | Wake::Retry | Wake::Restart
                    ) {
                        return;
                    }
                    delay = (delay * 2).min(Duration::from_secs(10));
                    continue;
                }
            }
        }
        let server = backend.as_mut().expect("backend started");
        let started = tokio::time::Instant::now();
        let _ = events.send(Event::Status("Connecting…".into())).await;
        let end = match auth::access_token(&http, &server.http_base, &server.secret).await {
            Ok(token) => {
                let endpoint = Endpoint {
                    http_base: server.http_base.clone(),
                    ws_base: server.ws_base.clone(),
                    auth: Auth::Bearer(token),
                    method: "direct",
                    socket_url: None,
                };
                session(
                    &http,
                    &endpoint,
                    Some(server),
                    &commands,
                    &events,
                    &mut durable,
                    "primary",
                    None,
                    Hooks::default(),
                )
                .await
                .map(|(end, _)| end)
                .map_err(|(failure, _)| failure.detail)
            }
            Err(error) => Err(format!("{error:#}")),
        };
        let lost = |reason: String| SupervisorState {
            phase: SupervisorPhase::Backoff,
            attempt,
            last_failure: Some(Failure::transient(Reason::Network, reason).at(Hop::Server)),
            retry_at: Some(crate::auth::now_ms() as i64 + delay.as_millis() as i64),
            ..Default::default()
        };
        match end {
            Ok(SessionEnd::Shutdown(done)) => {
                if let Some(server) = backend.take() {
                    server.stop().await;
                }
                let _ = done.send(());
                return;
            }
            Ok(SessionEnd::ServerExited(reason)) => {
                backend = None;
                let _ = events.send(Event::State(lost(reason.clone()))).await;
                let _ = events.send(Event::Disconnected(reason)).await;
            }
            Ok(SessionEnd::Restart) => {
                if let Some(server) = backend.take() {
                    server.stop().await;
                }
                let _ = events
                    .send(Event::Disconnected("Restarting the server…".into()))
                    .await;
                delay = Duration::from_millis(250);
                attempt = 0;
                continue;
            }
            Ok(SessionEnd::SocketClosed | SessionEnd::Dropped | SessionEnd::BetterRoute(_)) => {
                let _ = events.send(Event::State(lost("Reconnecting…".into()))).await;
                let _ = events
                    .send(Event::Disconnected("Reconnecting…".into()))
                    .await;
            }
            Err(error) => {
                let _ = events.send(Event::State(lost(error.clone()))).await;
                let _ = events.send(Event::Disconnected(error)).await;
            }
        }
        // Backoff resets only after a session stayed up.
        if started.elapsed() > Duration::from_secs(30) {
            delay = Duration::from_millis(250);
            attempt = 0;
        }
        match wait(&commands, Some(delay), &mut durable).await {
            Wake::Stop => {
                if let Some(server) = backend.take() {
                    server.stop().await;
                }
                return;
            }
            Wake::Restart => {
                if let Some(server) = backend.take() {
                    server.stop().await;
                }
            }
            Wake::Elapsed | Wake::Retry => {}
        }
        delay = (delay * 2).min(Duration::from_secs(10));
    }
}

/// Waits out a backoff (forever with `None`); returns early on a retry, and `Stop` when a
/// shutdown arrived or the channel closed. Stream and thread registrations made meanwhile are
/// kept for the next session.
async fn wait(
    commands: &async_channel::Receiver<Command>,
    delay: Option<Duration>,
    durable: &mut Durable,
) -> Wake {
    let deadline = tokio::time::sleep(delay.unwrap_or(Duration::from_secs(u32::MAX as u64)));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline, if delay.is_some() => return Wake::Elapsed,
            command = commands.recv() => match command {
                Ok(Command::Shutdown(done)) => {
                    let _ = done.send(());
                    return Wake::Stop;
                }
                Ok(Command::Retry) => return Wake::Retry,
                Ok(Command::RestartServer) => return Wake::Restart,
                Ok(Command::Routes(routes)) => durable.routes = Some(routes),
                Ok(Command::Subscribe { key, tag, payload }) => {
                    durable.cursors.remove(&key);
                    durable.streams.insert(key, (tag, payload));
                }
                Ok(Command::Unsubscribe(key)) => {
                    durable.cursors.remove(&key);
                    durable.streams.remove(&key);
                }
                Ok(Command::OpenThread(id)) => durable.open_thread = Some((id, ThreadCursor::default())),
                Ok(Command::CloseThread) => durable.open_thread = None,
                Ok(command) => refuse(command),
                Err(_) => return Wake::Stop,
            },
        }
    }
}

/// Opens the socket and waits for the first server config, the point a session is usable.
async fn open(endpoint: &Endpoint, http: &reqwest::Client) -> Result<Opened, Failure> {
    let url = match (&endpoint.socket_url, &endpoint.auth) {
        (Some(url), _) => url.clone(),
        (None, Auth::Bearer(token)) => {
            let ticket = auth::websocket_ticket(http, &endpoint.http_base, token).await?;
            auth::socket_url_via(&endpoint.ws_base, &ticket, endpoint.method)
        }
        (None, Auth::Dpop { .. }) => {
            return Err(Failure::blocked(Reason::Configuration, "The connection was not authorized."));
        }
    };
    // `CONNECTION_ESTABLISHMENT_TIMEOUT`: a cold server can be slow, but not this slow.
    let (rpc, closed) = tokio::time::timeout(Duration::from_secs(15), RpcClient::connect(&url))
        .await
        .map_err(|_| Failure::transient(Reason::Timeout, "The socket did not open in time.").at(Hop::Server))?
        .map_err(|error| Failure::transient(Reason::Transport, format!("{error:#}")).at(Hop::Server))?;
    let mut config = rpc.subscribe(
        "subscribeServerConfig",
        json!({
            "workspaceSnapshotsOnDemand": true,
            "hostPressure": true,
            "environmentThemes": true,
            "usageLimitSources": true,
            // The composer answers `/usage-limits` itself (`ui/composer/usage_limits.rs`).
            "usageLimitsCommand": true,
            // Unchanged model, command and skill lists stay off the wire.
            "providerStatusDeltas": true,
        }),
    );
    let first = tokio::time::timeout(Duration::from_secs(75), config.recv())
        .await
        .map_err(|_| {
            Failure::transient(Reason::Timeout, "The server config did not arrive in time.")
                .at(Hop::Server)
        })?;
    match first {
        Some(StreamEvent::Item(item)) => Ok(Opened {
            rpc,
            closed,
            config,
            first: item,
        }),
        Some(StreamEvent::End(Err(error))) => {
            Err(Failure::transient(Reason::RemoteUnavailable, format!("{error:#}")).at(Hop::Server))
        }
        _ => Err(Failure::transient(
            Reason::RemoteUnavailable,
            "The server config subscription ended.",
        )
        .at(Hop::Server)),
    }
}

/// One connected session: forwards the shell, config, thread and named streams, and serves
/// commands until the socket, the server or the channel ends it. The bool says whether it came
/// up (the first config arrived).
#[allow(clippy::too_many_arguments)]
async fn session(
    http: &reqwest::Client,
    endpoint: &Endpoint,
    mut server: Option<&mut backend::Backend>,
    commands: &async_channel::Receiver<Command>,
    events: &Emitter,
    durable: &mut Durable,
    route_id: &str,
    opened: Option<Opened>,
    hooks: Hooks,
) -> Result<(SessionEnd, bool), (Failure, bool)> {
    let opened = match opened {
        Some(opened) => opened,
        None => open(endpoint, http).await.map_err(|failure| (failure, false))?,
    };
    let Opened {
        rpc,
        mut closed,
        config,
        first,
    } = opened;
    let learn = hooks.learn.then(|| route_id.to_owned());
    if let Some(route) = &learn
        && let Some(reported) = direct_endpoints(&first)
    {
        let _ = events
            .send(Event::DirectEndpoints {
                route: route.clone(),
                reported,
            })
            .await;
    }
    let _ = events.send(Event::Config(first)).await;
    let mut tasks = vec![forward_config(config, events.clone(), learn)];
    let _ = events.send(Event::Connected).await;
    let _ = events
        .send(Event::State(SupervisorState {
            phase: SupervisorPhase::Connected,
            attempt: 0,
            active_route: Some(route_id.to_owned()),
            refused_routes: hooks.refused.clone(),
            ..Default::default()
        }))
        .await;
    let switch = hooks.switch.clone();
    let switched = async {
        if let Some(switch) = &switch
            && let Ok(route) = switch.recv().await
        {
            return route;
        }
        std::future::pending::<String>().await
    };
    tokio::pin!(switched);
    tasks.push(forward(
        rpc.subscribe("orchestration.subscribeShell", json!({})),
        events.clone(),
        Event::Shell,
    ));

    let mut thread_task: Option<JoinHandle<()>> = durable
        .open_thread
        .clone()
        .map(|(thread_id, cursor)| subscribe_thread(&rpc, events, thread_id, cursor));
    let mut stream_tasks: HashMap<String, JoinHandle<()>> = HashMap::new();
    for (key, (tag, payload)) in &durable.streams {
        let cursor = (*tag == SUBSCRIBE_THREAD)
            .then(|| durable.cursors.entry(key.clone()).or_default().clone());
        stream_tasks.insert(
            key.clone(),
            subscribe_stream(&rpc, events, key.clone(), tag, payload.clone(), cursor),
        );
    }
    let owns_server = server.is_some();
    let exited = async {
        match server.as_mut() {
            Some(server) => server.exited().await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(exited);
    let end = loop {
        tokio::select! {
            _ = &mut closed => break SessionEnd::SocketClosed,
            route = &mut switched => break SessionEnd::BetterRoute(route),
            status = &mut exited => {
                let reason = match status {
                    Ok(status) => format!("The server stopped ({status}). Restarting…"),
                    Err(error) => format!("The server stopped ({error}). Restarting…"),
                };
                break SessionEnd::ServerExited(reason);
            }
            command = commands.recv() => match command {
                Err(_) => break SessionEnd::Dropped,
                Ok(Command::Shutdown(done)) => break SessionEnd::Shutdown(done),
                Ok(Command::RestartServer) if owns_server => break SessionEnd::Restart,
                Ok(Command::RestartServer) => {}
                Ok(Command::Retry) => {}
                Ok(Command::Routes(routes)) => {
                    if let Some((shared, nudge)) = &hooks.routes {
                        *shared.lock().unwrap_or_else(|e| e.into_inner()) = routes.clone();
                        nudge.notify_one();
                    }
                    durable.routes = Some(routes);
                }
                Ok(Command::OpenThread(thread_id)) => {
                    if let Some(task) = thread_task.take() {
                        task.abort();
                    }
                    let cursor = ThreadCursor::default();
                    durable.open_thread = Some((thread_id.clone(), cursor.clone()));
                    thread_task = Some(subscribe_thread(&rpc, events, thread_id, cursor));
                }
                Ok(Command::CloseThread) => {
                    if let Some(task) = thread_task.take() {
                        task.abort();
                    }
                    durable.open_thread = None;
                }
                Ok(Command::Subscribe { key, tag, payload }) => {
                    if let Some(task) = stream_tasks.remove(&key) {
                        task.abort();
                    }
                    durable.streams.insert(key.clone(), (tag, payload.clone()));
                    let cursor = (tag == SUBSCRIBE_THREAD).then(|| {
                        let cursor = ThreadCursor::default();
                        durable.cursors.insert(key.clone(), cursor.clone());
                        cursor
                    });
                    stream_tasks.insert(key.clone(), subscribe_stream(&rpc, events, key, tag, payload, cursor));
                }
                Ok(Command::Unsubscribe(key)) => {
                    durable.cursors.remove(&key);
                    durable.streams.remove(&key);
                    if let Some(task) = stream_tasks.remove(&key) {
                        task.abort();
                    }
                }
                Ok(Command::Stream { tag, payload, items }) => {
                    let mut stream = rpc.subscribe(tag, payload);
                    tokio::spawn(async move {
                        while let Some(event) = stream.recv().await {
                            let item = match event {
                                StreamEvent::Item(value) => StreamItem::Item(value),
                                StreamEvent::End(result) => {
                                    let _ = items
                                        .send(StreamItem::End(result.map_err(|e| format!("{e:#}"))))
                                        .await;
                                    return;
                                }
                            };
                            if items.send(item).await.is_err() {
                                return;
                            }
                        }
                    });
                }
                Ok(Command::Upload { url, content_type, body, reply }) => {
                    let request = http
                        .post(join(&endpoint.http_base, &url))
                        .header(reqwest::header::CONTENT_TYPE, content_type)
                        .timeout(Duration::from_secs(5 * 60))
                        .body(body);
                    tokio::spawn(async move {
                        let result = match request.send().await {
                            Ok(res) if res.status().is_success() => Ok(Value::Null),
                            Ok(res) => Err(format!("Upload rejected ({})", res.status().as_u16())),
                            Err(error) => Err(format!("{error:#}")),
                        };
                        let _ = reply.send(result).await;
                    });
                }
                Ok(Command::Http { method, path, body, timeout, headers, reply }) => {
                    let url = join(&endpoint.http_base, &path);
                    let request = match method {
                        "GET" => http.get(&url),
                        _ => http.post(&url),
                    };
                    let mut request = endpoint.auth.apply(request, method, &url).timeout(timeout);
                    for (name, value) in headers {
                        request = request.header(name, value);
                    }
                    let request = match body {
                        Some(body) => request.json(&body),
                        None => request,
                    };
                    tokio::spawn(async move {
                        let result = match request.send().await {
                            Ok(res) if res.status().is_success() => {
                                res.json::<Value>().await.map_err(|error| format!("{error:#}"))
                            }
                            Ok(res) => {
                                let status = res.status().as_u16();
                                let body: Value = res.json().await.unwrap_or(Value::Null);
                                Err(body
                                    .get("message")
                                    .or_else(|| body.get("detail"))
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("Request failed ({status})")))
                            }
                            Err(error) => Err(format!("{error:#}")),
                        };
                        let _ = reply.send(result).await;
                    });
                }
                Ok(Command::Raw { method, path, body, timeout, reply }) => {
                    let url = join(&endpoint.http_base, &path);
                    let request = match method {
                        "GET" => raw_http().get(&url),
                        _ => raw_http().post(&url),
                    };
                    let request = endpoint.auth.apply(request, method, &url).timeout(timeout);
                    tokio::spawn(raw_request(request, body, reply));
                }
                Ok(Command::Origin(reply)) => {
                    let _ = reply.try_send(endpoint.http_base.clone());
                }
                Ok(Command::Call { tag, payload, reply }) => {
                    let pending = rpc.start_call(tag, payload);
                    let events = events.clone();
                    tokio::spawn(async move {
                        let result = pending.await.map_err(|error| format!("{error:#}"));
                        match reply {
                            Some(reply) => {
                                let _ = reply.send(result).await;
                            }
                            None => {
                                if let Err(error) = result {
                                    let _ = events.send(Event::Error(error)).await;
                                }
                            }
                        }
                    });
                }
            },
        }
    };
    for task in tasks
        .into_iter()
        .chain(thread_task)
        .chain(stream_tasks.into_values())
    {
        task.abort();
    }
    Ok((end, true))
}

/// `Command::Raw`'s own client: credentials and audio never follow a redirect.
fn raw_http() -> &'static reqwest::Client {
    static HTTP: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default()
    });
    &HTTP
}

async fn raw_request(request: reqwest::RequestBuilder, body: RawBody, reply: RawReply) {
    let request = match body {
        RawBody::None => request,
        RawBody::Json(body) => request.json(&body),
        RawBody::Bytes(bytes) => request
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes),
    };
    let result = match request.send().await {
        Ok(res) if res.status().is_success() => match res.bytes().await {
            Ok(bytes) if bytes.is_empty() => Ok(Value::Null),
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| (0, json!({ "message": error.to_string() }))),
            Err(error) => Err((0, json!({ "message": format!("{error:#}") }))),
        },
        Ok(res) => {
            let status = res.status().as_u16();
            Err((status, res.json().await.unwrap_or(Value::Null)))
        }
        Err(error) => Err((0, json!({ "message": format!("{error:#}") }))),
    };
    let _ = reply.send(result).await;
}

/// A server-relative URL on the environment's origin; an absolute one is kept.
fn join(base: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        return path.to_owned();
    }
    match url::Url::parse(base).and_then(|base| base.join(path)) {
        Ok(url) => url.to_string(),
        Err(_) => format!("{}{path}", base.trim_end_matches('/')),
    }
}

/// A thread stream (`cursor` set) resumes from the last item it delivered.
fn subscribe_stream(
    rpc: &RpcClient,
    events: &Emitter,
    key: String,
    tag: &'static str,
    mut payload: Value,
    cursor: Option<ThreadCursor>,
) -> JoinHandle<()> {
    if let (Some(after), Some(object)) = (cursor.as_ref().and_then(ThreadCursor::get), payload.as_object_mut()) {
        object.insert("afterSequence".into(), after.into());
    }
    let stream = rpc.subscribe(tag, payload);
    forward(stream, events.clone(), move |item| {
        if let Some(cursor) = &cursor {
            cursor.track(&item);
        }
        Event::Stream {
            key: key.clone(),
            item,
        }
    })
}

fn subscribe_thread(
    rpc: &RpcClient,
    events: &Emitter,
    thread_id: String,
    cursor: ThreadCursor,
) -> JoinHandle<()> {
    let stream = rpc.subscribe(SUBSCRIBE_THREAD, thread_subscription(&thread_id, cursor.get()));
    forward(stream, events.clone(), move |item| {
        cursor.track(&item);
        Event::Thread {
            thread_id: thread_id.clone(),
            item,
        }
    })
}

/// The server's `directEndpoints` from a config snapshot, when it sent them.
fn direct_endpoints(item: &Value) -> Option<Vec<ReportedEndpoint>> {
    if item.get("type").and_then(Value::as_str) != Some("snapshot") {
        return None;
    }
    item.pointer("/config/directEndpoints").map(ReportedEndpoint::parse_all)
}

/// Forwards the config stream; with `learn`, each snapshot's direct endpoints too.
fn forward_config(
    mut stream: tokio::sync::mpsc::UnboundedReceiver<StreamEvent>,
    events: Emitter,
    learn: Option<String>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(event) = stream.recv().await {
            match event {
                StreamEvent::Item(item) => {
                    if let Some(route) = &learn
                        && let Some(reported) = direct_endpoints(&item)
                    {
                        let _ = events
                            .send(Event::DirectEndpoints {
                                route: route.clone(),
                                reported,
                            })
                            .await;
                    }
                    if !events.send(Event::Config(item)).await {
                        return;
                    }
                }
                StreamEvent::End(Err(error)) => {
                    let _ = events.send(Event::Error(format!("{error:#}"))).await;
                }
                StreamEvent::End(Ok(())) => {}
            }
        }
    })
}

fn forward(
    mut stream: tokio::sync::mpsc::UnboundedReceiver<StreamEvent>,
    events: Emitter,
    wrap: impl Fn(Value) -> Event + Send + 'static,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(event) = stream.recv().await {
            match event {
                StreamEvent::Item(item) => {
                    if !events.send(wrap(item)).await {
                        return;
                    }
                }
                StreamEvent::End(Err(error)) => {
                    let _ = events.send(Event::Error(format!("{error:#}"))).await;
                }
                StreamEvent::End(Ok(())) => {}
            }
        }
    })
}

/// `connectPairing` (`connection/onboarding.ts`): who answers at the address, then the one-time
/// code spent for a session there. With `expected`, an address that answers as another machine
/// is refused before the code is spent.
pub async fn pair(
    http: &reqwest::Client,
    host: &str,
    pairing_code: &str,
    expected: Option<&str>,
    key: Option<Arc<dpop::Key>>,
) -> Result<SavedEnvironment, String> {
    use crate::environment::pairing::{bearer_connection_id, resolve_pairing_target};
    let target = resolve_pairing_target(host, pairing_code)?;
    let descriptor = auth::descriptor(http, &target.http_base_url, auth::REMOTE_REQUEST_TIMEOUT)
        .await
        .map_err(|failure| failure.detail)?;
    let environment_id = descriptor
        .get("environmentId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let label = descriptor
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or(&environment_id)
        .to_owned();
    if let Some(expected) = expected
        && expected != environment_id
    {
        return Err(format!(
            "That address reaches {label}, a different machine. Add it as its own environment instead."
        ));
    }
    let connection_id = bearer_connection_id(&environment_id, &target.http_base_url);
    let mut route = SavedRoute::bearer(
        connection_id,
        target.http_base_url.clone(),
        target.ws_base_url,
        String::new(),
    );
    // A key-bound session renews itself, but only on a host that can renew it. The proof is
    // made before the one-time code is sent, so a device that cannot sign keeps it for bearer.
    let renews = descriptor
        .pointer("/capabilities/accessTokenRenewal")
        .and_then(Value::as_bool)
        == Some(true);
    match key.filter(|_| renews) {
        Some(key) => {
            let (access_token, expires_at_epoch_ms) =
                authorize::exchange_token(http, &key, &target.http_base_url, &target.credential, false)
                    .await
                    .map_err(|error| match error {
                        // A rejected pairing code carries no DPoP reason; only a reported DPoP
                        // failure gets its hint.
                        Ok((status, body)) if body.get("dpopFailureReason").is_some() => {
                            authorize::dpop_failure(status, &body, crate::environment::Via::Direct).detail
                        }
                        Ok((401, _)) => "The pairing code is invalid or has expired.".to_owned(),
                        Ok((status, body)) => Failure::from_status(status, &body).detail,
                        Err(failure) => failure.detail,
                    })?;
            if let SavedRoute::Bearer { dpop, .. } = &mut route {
                *dpop = Some(DpopCredential {
                    access_token,
                    expires_at_epoch_ms,
                });
            }
        }
        None => {
            let token = auth::pair(http, &target.http_base_url, &target.credential)
                .await
                .map_err(|failure| failure.detail)?;
            if let SavedRoute::Bearer { token: saved, .. } = &mut route {
                *saved = token;
            }
        }
    }
    Ok(SavedEnvironment {
        environment_id,
        label,
        routes: vec![route],
        enabled: true,
        descriptor: Some(descriptor),
    })
}

/// The HTTP client for T3 Code servers. Like the Electron app's Node `fetch`, it ignores the
/// environment's proxy variables, which would otherwise route even the bundled server's loopback
/// traffic through a proxy.
pub fn server_http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap_or_default()
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

mod pr_routing;
mod remote;
#[cfg(test)]
mod relay_tests;
#[cfg(test)]
mod tests;
