//! The environments as the UI sees them (`state/environments.ts`, `connection/catalog.ts`): the
//! saved catalog, each environment's supervisor state and server config, and the commands that
//! add, switch, retry and remove them. The merged shell lives in `ShellStore`; this store knows
//! which environment each part of it came from.

use super::catalog::{Catalog, SavedEnvironment, SavedRoute};
use super::{EnvId, Phase, SupervisorPhase, SupervisorState};
use crate::client::Event;
use crate::model::config::ServerConfig;
use crate::state::{ConfigStore, Connection, Page, Route, Stores};
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set when a change needs the app to start again (`setLocalEnvironmentEnabled` relaunches).
pub static RELAUNCH: AtomicBool = AtomicBool::new(false);

pub struct EnvironmentsStore {
    pub catalog: Catalog,
    /// Whether the bundled server runs this session; the switch applies on the next launch.
    pub local_running: bool,
    /// The environment the app falls back to: the primary, or the first remote without it.
    pub main: EnvId,
    pub states: HashMap<EnvId, SupervisorState>,
    pub configs: HashMap<EnvId, Entity<ConfigStore>>,
    /// The primary's own environment id, once its config arrived.
    pub primary_id: Option<String>,
    /// "Run on" for a new thread with no project yet, when it is not the main environment.
    pub draft_host: Option<EnvId>,
    /// "Auto balance" picked for the draft (`autoEnvironmentLabel`).
    pub auto_balance: bool,
    /// The T3 Connect account and the environments it lists.
    pub cloud: super::cloud::CloudState,
    /// T3 Connect devices waiting on the connected environments.
    pub approvals: super::approvals::Approvals,
    /// The T3 Connect account's pages: its environments, mobile clients and T3 Chat link.
    pub account: super::account::Account,
}

/// One environment as a list or map shows it.
#[derive(Clone)]
pub struct EnvironmentView {
    pub id: EnvId,
    pub label: String,
    /// Saved in this client; the primary is not.
    pub saved: Option<SavedEnvironment>,
    pub enabled: bool,
    pub state: SupervisorState,
    pub phase: Phase,
    /// The server's `environment` descriptor: from its config, else the last one seen.
    pub environment: Option<Value>,
    /// `resolveEnvironmentMachineKind`.
    pub machine: &'static str,
    /// The relay's last health check of a T3 Connect environment.
    pub relay_health: Option<super::diagnosis::RelayHealth>,
}

impl EnvironmentView {
    pub fn is_primary(&self) -> bool {
        self.id.is_primary()
    }

    pub fn version(&self) -> Option<String> {
        let environment = self.environment.as_ref()?;
        environment
            .get("serverVersion")
            .or_else(|| environment.get("version"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    pub fn machine_icon(&self) -> gpui_kit::assets::IconName {
        super::machine_icon(self.machine)
    }

    pub fn routes(&self) -> &[SavedRoute] {
        self.saved.as_ref().map_or(&[], |saved| &saved.routes)
    }

    pub fn connected(&self) -> bool {
        self.phase == Phase::Connected
    }

    /// `useConnectionDiagnosis`: what failed, while it is on and not connected.
    pub fn diagnosis(&self) -> Option<super::diagnosis::Diagnosis> {
        if !self.enabled || matches!(self.phase, Phase::Connected | Phase::Unsupported) {
            return None;
        }
        let relay_only = self.routes().len() == 1
            && self.saved.as_ref().is_some_and(|s| s.relay_managed());
        // With a direct route as well, the relay's health says nothing about the route in use.
        super::diagnosis::present(
            &self.label,
            &self.state,
            if relay_only { super::Via::Relay } else { super::Via::Direct },
            self.relay_health.as_ref().filter(|_| relay_only),
            env!("T3_APP_VERSION"),
            self.version().as_deref(),
        )
    }
}

/// The main environment for a catalog: the primary while it runs, else the first saved one on.
pub fn main_env(catalog: &Catalog) -> EnvId {
    if catalog.local_environment_enabled {
        return EnvId::primary();
    }
    catalog
        .environments
        .iter()
        .find(|e| e.enabled)
        .map(|e| EnvId::new(&e.environment_id))
        .unwrap_or_default()
}

/// Starts the client for the saved catalog: the bundled server only with the local environment.
pub fn start_client() -> crate::client::ClientHandle {
    let catalog = Catalog::load();
    crate::client::start_with(catalog.local_environment_enabled, main_env(&catalog))
}

impl EnvironmentsStore {
    pub fn new(catalog: Catalog, primary_config: Entity<ConfigStore>) -> Self {
        let main = main_env(&catalog);
        let mut configs = HashMap::new();
        configs.insert(main.clone(), primary_config);
        Self {
            local_running: catalog.local_environment_enabled,
            catalog,
            main,
            states: HashMap::new(),
            configs,
            primary_id: None,
            draft_host: None,
            auto_balance: false,
            cloud: Default::default(),
            approvals: Default::default(),
            account: Default::default(),
        }
    }

    /// How many environments the app talks to: one keeps every multi-environment control away.
    pub fn count(&self) -> usize {
        usize::from(self.local_running)
            + self
                .catalog
                .environments
                .iter()
                .filter(|e| e.enabled && !self.is_primary_twin(&e.environment_id))
                .count()
    }

    pub fn multiple(&self) -> bool {
        self.count() > 1
    }

    /// A saved environment that is this app's own server, paired as a remote.
    pub fn is_primary_twin(&self, environment_id: &str) -> bool {
        self.local_running && self.primary_id.as_deref() == Some(environment_id)
    }

    pub fn state(&self, env: &EnvId) -> SupervisorState {
        self.states.get(env).cloned().unwrap_or_default()
    }

    pub fn phase(&self, env: &EnvId) -> Phase {
        let enabled = env.is_primary() && self.local_running
            || self
                .catalog
                .get(env.as_str())
                .is_some_and(|saved| saved.enabled);
        if !enabled {
            return Phase::Available;
        }
        self.state(env).phase()
    }
}

impl Stores {
    /// Whether more than one environment is in play, which is when labels and pickers show.
    pub fn multiple_environments(&self, cx: &App) -> bool {
        self.environments.read(cx).multiple()
    }

    pub fn main_env(&self, cx: &App) -> EnvId {
        self.environments.read(cx).main.clone()
    }

    pub fn config_for(&self, env: &EnvId, cx: &App) -> Entity<ConfigStore> {
        let store = self.environments.read(cx);
        store
            .configs
            .get(env)
            .or_else(|| store.configs.get(&store.main))
            .cloned()
            .unwrap_or_else(|| self.config.clone())
    }

    /// The config of the environment the routed view shows: a remote thread's providers come
    /// from its own server.
    pub fn view_config(&self, cx: &App) -> Entity<ConfigStore> {
        self.config_for(&self.view_env(cx), cx)
    }

    /// The primary (while it runs) and the saved environments, in catalog order.
    pub fn environment_views(&self, cx: &App) -> Vec<EnvironmentView> {
        let store = self.environments.read(cx);
        let mut views = Vec::new();
        if store.local_running {
            let env = EnvId::primary();
            let config = store.configs.get(&env).map(|c| &c.read(cx).config);
            let environment = config.and_then(|c| c.raw.get("environment").cloned());
            views.push(EnvironmentView {
                label: config
                    .map(ServerConfig::environment_label)
                    .unwrap_or_else(|| crate::i18n::t_ctx("Local", "machine location")),
                machine: super::machine_kind(environment.as_ref(), config.map(|c| &c.settings)),
                environment,
                saved: None,
                enabled: true,
                state: store.state(&env),
                phase: store.phase(&env),
                relay_health: None,
                id: env,
            });
        }
        for saved in &store.catalog.environments {
            if store.is_primary_twin(&saved.environment_id) {
                continue;
            }
            let env = EnvId::new(&saved.environment_id);
            let config = store
                .configs
                .get(&env)
                .map(|c| &c.read(cx).config)
                .filter(|c| !c.raw.is_null());
            let environment = config
                .and_then(|c| c.raw.get("environment").cloned())
                .or_else(|| saved.descriptor.clone());
            views.push(EnvironmentView {
                label: saved.label.clone(),
                machine: super::machine_kind(environment.as_ref(), config.map(|c| &c.settings)),
                environment,
                enabled: saved.enabled,
                state: store.state(&env),
                phase: store.phase(&env),
                relay_health: store
                    .cloud
                    .discovery
                    .get(&saved.environment_id)
                    .and_then(|d| d.status.as_ref())
                    .map(|status| status.health()),
                saved: Some(saved.clone()),
                id: env,
            });
        }
        views
    }

    pub fn environment_view(&self, env: &EnvId, cx: &App) -> Option<EnvironmentView> {
        self.environment_views(cx).into_iter().find(|v| &v.id == env)
    }

    /// Which environment a thread is on.
    pub fn thread_env(&self, thread_id: &str, cx: &App) -> EnvId {
        match self.shell.read(cx).shell.thread(thread_id) {
            Some(thread) => thread.environment_id.clone(),
            None => self.client.owner_of(thread_id),
        }
    }

    pub fn project_env(&self, project_id: &str, cx: &App) -> EnvId {
        match self.shell.read(cx).shell.project(project_id) {
            Some(project) => project.environment_id.clone(),
            None => self.client.owner_of(project_id),
        }
    }

    /// The environment the window shows: the routed thread's or draft's. Settings and the
    /// workspace pages are the main environment's.
    pub fn view_env(&self, cx: &App) -> EnvId {
        match self.nav.read(cx).view() {
            Route::Thread(id) => self.thread_env(id, cx),
            Route::Draft {
                project_id: Some(project),
            } => self.project_env(project, cx),
            Route::Draft { project_id: None } => self
                .environments
                .read(cx)
                .draft_host
                .clone()
                .unwrap_or_else(|| self.main_env(cx)),
            Route::Settings | Route::Page(_) => self.main_env(cx),
        }
    }

    /// Points the client at the view's environment; the routed modal (Settings, Usage) and
    /// workspace pages speak to the main one.
    pub fn sync_view_env(&self, cx: &App) {
        if !self.environments.read(cx).multiple() {
            self.client.set_view(None);
            return;
        }
        let route = &self.nav.read(cx).route;
        let env = match route {
            Route::Settings | Route::Page(Page::Usage) => None,
            _ => Some(self.view_env(cx)),
        };
        self.client.set_view(env.as_ref());
    }

    /// `environmentUnreachableAtom` for a thread: it belongs to an environment this app knows
    /// but is not connected to (switched off).
    pub fn thread_unreachable(&self, thread_id: &str, cx: &App) -> bool {
        if self.shell.read(cx).shell.thread(thread_id).is_some() {
            return false;
        }
        let env = self.client.owner_of(thread_id);
        if env == self.main_env(cx) {
            return false;
        }
        !self.client.is_connected(&env)
    }

    /// Applies one tagged event about an environment's connection or config.
    pub(crate) fn handle_environment(&self, env: EnvId, event: Event, cx: &mut App) -> Option<(EnvId, Event)> {
        let main = self.main_env(cx);
        // A supervisor ends at its next command once its environment is switched off or removed;
        // what it said meanwhile is dropped.
        if !env.is_primary()
            && self
                .environments
                .read(cx)
                .catalog
                .get(env.as_str())
                .is_none_or(|saved| !saved.enabled)
        {
            return None;
        }
        if let Event::Stream { key, item } = &event
            && let Some(watched) = key.strip_prefix(super::approvals::STREAM_KEY)
        {
            self.apply_approvals(&EnvId::new(watched), item, cx);
            return None;
        }
        let resync = matches!(event, Event::State(_))
            || matches!(&event, Event::Config(item) if item.get("type").and_then(Value::as_str) == Some("snapshot"));
        let handled = self.handle_environment_event(env, event, main, cx);
        if resync {
            self.sync_approvals(cx);
        }
        handled
    }

    fn handle_environment_event(&self, env: EnvId, event: Event, main: EnvId, cx: &mut App) -> Option<(EnvId, Event)> {
        match event {
            Event::State(state) => {
                if env == main && !env.is_primary() {
                    // The main remote stands in for the primary's connection notices.
                    let connection = match state.phase {
                        SupervisorPhase::Connected => Connection::Connected,
                        SupervisorPhase::Connecting | SupervisorPhase::Available => {
                            Connection::Starting("Connecting…".into())
                        }
                        SupervisorPhase::Backoff | SupervisorPhase::Blocked => Connection::Lost(
                            state
                                .last_failure
                                .as_ref()
                                .map(|f| f.detail.clone())
                                .unwrap_or_else(|| "Reconnecting…".into()),
                        ),
                    };
                    self.shell.update(cx, |store, cx| {
                        if store.connection != connection {
                            store.connection = connection;
                            cx.notify();
                        }
                    });
                }
                let changed = self.environments.update(cx, |store, cx| {
                    let changed = store.states.get(&env) != Some(&state);
                    if changed {
                        store.states.insert(env, state);
                        cx.notify();
                    }
                    changed
                });
                if changed {
                    self.sync_pull_request_routing(cx);
                }
                None
            }
            Event::Descriptor(descriptor) => {
                self.environments.update(cx, |store, cx| {
                    if store.catalog.get(env.as_str()).and_then(|s| s.descriptor.as_ref())
                        != Some(&descriptor)
                    {
                        store.catalog.set_descriptor(env.as_str(), descriptor);
                        store.catalog.save();
                        cx.notify();
                    }
                });
                None
            }
            Event::DirectEndpoints { route, reported } => {
                self.learn_routes(&env, &route, &reported, cx);
                None
            }
            Event::RouteCredential { route, credential } => {
                self.update_route(&env, &route, cx, |saved| {
                    if let SavedRoute::Bearer { dpop, .. } = saved {
                        *dpop = Some(credential);
                    }
                });
                None
            }
            Event::SshCredential { route, token } => {
                self.update_route(&env, &route, cx, |saved| {
                    if let SavedRoute::Ssh { token: saved, .. } = saved {
                        *saved = token;
                    }
                });
                None
            }
            Event::Config(item) if env != main => {
                let config = self.environments.update(cx, |store, cx| {
                    let created = !store.configs.contains_key(&env);
                    let config = store
                        .configs
                        .entry(env.clone())
                        .or_insert_with(|| {
                            cx.new(|_| ConfigStore {
                                config: ServerConfig::default(),
                            })
                        })
                        .clone();
                    if created || item.get("type").and_then(Value::as_str) == Some("snapshot") {
                        cx.notify();
                    }
                    config
                });
                config.update(cx, |store, cx| {
                    store.config.apply(&item);
                    cx.notify();
                });
                None
            }
            Event::Config(item) if env.is_primary() => {
                let id = item
                    .pointer("/config/environment/environmentId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(id) = id {
                    self.adopt_primary_id(id, cx);
                }
                Some((env, Event::Config(item)))
            }
            Event::Shell(item) if env != main => {
                self.own_rows(&env, &item);
                self.shell.update(cx, |store, cx| {
                    store.shell.apply_env(&env, &item);
                    cx.notify();
                });
                // The routed thread may only now be known to be on this environment.
                self.sync_view_env(cx);
                self.reopen_thread(cx);
                None
            }
            other => Some((env, other)),
        }
    }

    /// Learns the primary's environment id, and stops dialling a saved copy of it.
    fn adopt_primary_id(&self, id: String, cx: &mut App) {
        let twin = self.environments.update(cx, |store, cx| {
            if store.primary_id.as_deref() == Some(id.as_str()) {
                return false;
            }
            store.primary_id = Some(id.clone());
            cx.notify();
            store.catalog.get(&id).is_some()
        });
        self.sync_pull_request_routing(cx);
        if twin {
            let env = EnvId::new(&id);
            self.client.disconnect(&env);
            self.shell.update(cx, |store, cx| {
                store.shell.forget_env(&env);
                cx.notify();
            });
        }
    }

    /// Keeps the client's routing table in step with a remote environment's shell.
    fn own_rows(&self, env: &EnvId, item: &Value) {
        let ids = |list: Option<&Value>| {
            list.and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.get("id").and_then(Value::as_str).map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        match item.get("kind").and_then(Value::as_str) {
            Some("snapshot") => {
                let snapshot = item.get("snapshot");
                self.client.own(env, ids(snapshot.and_then(|s| s.get("projects"))));
                self.client.own(env, ids(snapshot.and_then(|s| s.get("threads"))));
            }
            Some("project.updated") => {
                self.client.own(env, ids(Some(&Value::Array(item.get("project").into_iter().cloned().collect()))));
            }
            Some("thread.updated") => {
                self.client.own(env, ids(Some(&Value::Array(item.get("thread").into_iter().cloned().collect()))));
            }
            Some("thread.removed") => {
                if let Some(id) = item.get("threadId").and_then(Value::as_str) {
                    self.client.disown([id.to_owned()]);
                }
            }
            Some("project.removed") => {
                if let Some(id) = item.get("projectId").and_then(Value::as_str) {
                    self.client.disown([id.to_owned()]);
                }
            }
            _ => {}
        }
    }

    /// Opens the routed thread's stream on the environment it is on now.
    pub(crate) fn reopen_thread(&self, cx: &App) {
        let thread = self.thread.read(cx).thread_id.clone();
        if let Some(id) = thread {
            let env = self.client.route(Some(&serde_json::json!({ "threadId": id })));
            if self.opened_on.borrow().as_ref() != Some(&env) {
                *self.opened_on.borrow_mut() = Some(env);
                self.client.open_thread(Some(&id));
            }
        }
    }

    // Commands (`environmentCatalog.*`).

    fn save_catalog(&self, cx: &mut App, change: impl FnOnce(&mut Catalog) -> bool) -> bool {
        let changed = self.environments.update(cx, |store, cx| {
            let changed = change(&mut store.catalog);
            if changed {
                store.catalog.save();
                cx.notify();
            }
            changed
        });
        if changed {
            self.sync_pull_request_routing(cx);
        }
        changed
    }

    /// The primary's pull request sharing key: its own id at its address, once it named itself.
    fn primary_routing_key(store: &EnvironmentsStore) -> Option<(String, String)> {
        let id = store.primary_id.clone()?;
        let key = super::pr_routing::primary_key(&id, &crate::backend::http_base()?)?;
        Some((id, key))
    }

    /// `pullRequestRoutingPermissionFor` and whether the environment has a key to trust at all.
    pub fn pull_request_routing(&self, env: &EnvId, cx: &App) -> (super::pr_routing::Permission, bool) {
        let store = self.environments.read(cx);
        let catalog = &store.catalog;
        let key = if env.is_primary() {
            Self::primary_routing_key(store).map(|(_, key)| key)
        } else {
            catalog
                .get(env.as_str())
                .and_then(|saved| super::pr_routing::connection_key(env.as_str(), &saved.routes))
        };
        (
            super::pr_routing::permission_for(key.as_deref(), &catalog.pull_request_routing),
            key.is_some(),
        )
    }

    /// `setPullRequestRoutingPermission`.
    pub fn set_pull_request_routing(&self, env: &EnvId, permission: super::pr_routing::Permission, cx: &mut App) {
        let primary = env
            .is_primary()
            .then(|| Self::primary_routing_key(self.environments.read(cx)))
            .flatten();
        self.save_catalog(cx, |catalog| match &primary {
            Some((id, key)) => super::pr_routing::set(&mut catalog.pull_request_routing, id, key, permission),
            None => catalog.set_pull_request_routing(env.as_str(), permission),
        });
    }

    /// Hands the client which environments may answer each other's pull request requests.
    pub(crate) fn sync_pull_request_routing(&self, cx: &App) {
        use super::pr_routing::{Trust, is_loopback, permission_for};
        let store = self.environments.read(cx);
        let catalog = &store.catalog;
        let mut trust = Vec::new();
        let primary = EnvId::primary();
        if store.local_running && store.phase(&primary) != Phase::Unsupported {
            let key = Self::primary_routing_key(store).map(|(_, key)| key);
            trust.push((
                primary,
                Trust {
                    permission: permission_for(key.as_deref(), &catalog.pull_request_routing),
                    local: true,
                },
            ));
        }
        for saved in &catalog.environments {
            let env = EnvId::new(&saved.environment_id);
            if !saved.enabled || store.is_primary_twin(&saved.environment_id) || store.phase(&env) == Phase::Unsupported {
                continue;
            }
            trust.push((
                env,
                Trust {
                    permission: catalog.pull_request_routing(&saved.environment_id),
                    local: is_loopback(saved.routes.first().and_then(SavedRoute::http_base_url)),
                },
            ));
        }
        self.client.set_pull_request_routing(trust);
    }

    /// `environmentCatalog.register`: saves a paired environment and connects it. Pairing an
    /// environment again adds its route.
    pub fn register_environment(&self, saved: SavedEnvironment, cx: &mut App) {
        let env = EnvId::new(&saved.environment_id);
        self.save_catalog(cx, |catalog| {
            catalog.register(saved);
            true
        });
        let saved = self.environments.read(cx).catalog.get(env.as_str()).cloned();
        let Some(saved) = saved else { return };
        if self.client.is_connected(&env) {
            self.client.set_routes(&env, saved.routes.clone());
            self.client.retry(&env);
        } else {
            self.client.connect(&saved);
        }
        self.sync_view_env(cx);
    }

    /// `environmentCatalog.setEnabled`: off stops dialling it and hides its threads.
    pub fn set_environment_enabled(&self, env: &EnvId, enabled: bool, cx: &mut App) {
        if !self.save_catalog(cx, |catalog| catalog.set_enabled(env.as_str(), enabled)) {
            return;
        }
        if enabled {
            if let Some(saved) = self.environments.read(cx).catalog.get(env.as_str()).cloned() {
                self.client.connect(&saved);
            }
        } else {
            self.client.disconnect(env);
            self.environments.update(cx, |store, cx| {
                store.states.remove(env);
                if store.draft_host.as_ref() == Some(env) {
                    store.draft_host = None;
                }
                cx.notify();
            });
            self.shell.update(cx, |store, cx| {
                store.shell.forget_env(env);
                cx.notify();
            });
        }
        self.sync_view_env(cx);
    }

    /// `environmentCatalog.remove`: forgets it, its credentials and its rows.
    pub fn remove_environment(&self, env: &EnvId, cx: &mut App) {
        // A removed SSH environment's forward closes, and a server this app started stops.
        let ssh: Vec<super::catalog::SshTarget> = self
            .environments
            .read(cx)
            .catalog
            .get(env.as_str())
            .map(|saved| {
                saved
                    .routes
                    .iter()
                    .filter_map(|route| match route {
                        SavedRoute::Ssh { target, .. } => Some(target.clone()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for target in ssh {
            self.client.spawn(async move { super::ssh::disconnect(&target).await });
        }
        self.client.disconnect(env);
        self.client.forget(env);
        self.save_catalog(cx, |catalog| {
            catalog.remove(env.as_str());
            true
        });
        self.environments.update(cx, |store, cx| {
            store.states.remove(env);
            store.configs.remove(env);
            if store.draft_host.as_ref() == Some(env) {
                store.draft_host = None;
            }
            cx.notify();
        });
        self.shell.update(cx, |store, cx| {
            store.shell.forget_env(env);
            cx.notify();
        });
        self.sync_view_env(cx);
    }

    /// `environmentCatalog.retryNow`.
    pub fn retry_environment(&self, env: &EnvId) {
        self.client.retry(env);
    }

    pub fn rename_environment(&self, env: &EnvId, label: &str, cx: &mut App) {
        self.save_catalog(cx, |catalog| catalog.rename(env.as_str(), label));
    }

    pub fn remove_route(&self, env: &EnvId, route_id: &str, cx: &mut App) {
        if self.save_catalog(cx, |catalog| catalog.remove_route(env.as_str(), route_id)) {
            self.push_routes(env, cx);
        }
    }

    pub fn reorder_routes(&self, env: &EnvId, route_ids: &[String], cx: &mut App) {
        if self.save_catalog(cx, |catalog| catalog.reorder_routes(env.as_str(), route_ids)) {
            self.push_routes(env, cx);
        }
    }

    /// `learnRoutes`: the addresses the server reported, merged into the saved routes. Learned
    /// routes reuse the active route's credential, so pairing trust is unchanged.
    fn learn_routes(&self, env: &EnvId, active: &str, reported: &[super::routes::ReportedEndpoint], cx: &mut App) {
        let Some(saved) = self.environments.read(cx).catalog.get(env.as_str()).cloned() else {
            return;
        };
        let active = match saved.routes.iter().find(|r| r.id() == active) {
            Some(route) => route.clone(),
            None if active == super::pairing::RELAY_ROUTE_ID => SavedRoute::Relay,
            None => return,
        };
        // This client is no HTTPS page, so plain HTTP routes are usable.
        let Some(routes) =
            super::routes::merge_learned_routes(env.as_str(), &saved.routes, &active, reported, true)
        else {
            return;
        };
        if self.save_catalog(cx, |catalog| catalog.set_routes(env.as_str(), routes)) {
            self.push_routes(env, cx);
        }
    }

    /// Replaces one saved route's credential and hands the routes to the supervisor.
    fn update_route(&self, env: &EnvId, route: &str, cx: &mut App, change: impl FnOnce(&mut SavedRoute)) {
        let changed = self.save_catalog(cx, |catalog| {
            let Some(saved) = catalog.environments.iter_mut().find(|e| e.environment_id == env.as_str()) else {
                return false;
            };
            let Some(target) = saved.routes.iter_mut().find(|r| r.id() == route) else {
                return false;
            };
            let before = target.clone();
            change(target);
            *target != before
        });
        if changed {
            self.push_routes(env, cx);
        }
    }

    fn push_routes(&self, env: &EnvId, cx: &App) {
        if let Some(saved) = self.environments.read(cx).catalog.get(env.as_str()) {
            self.client.set_routes(env, saved.routes.clone());
        }
    }

    /// `setLocalEnvironmentEnabled`: saved, then the app starts again with or without its server.
    pub fn set_local_environment_enabled(&self, enabled: bool, cx: &mut App) {
        self.save_catalog(cx, |catalog| {
            let changed = catalog.local_environment_enabled != enabled;
            catalog.local_environment_enabled = enabled;
            changed
        });
        RELAUNCH.store(true, Ordering::Release);
        cx.dispatch_action(&crate::Quit);
    }

    /// "Run on" for a draft: a project's own environment, or the main one.
    pub fn set_draft_host(&self, env: Option<EnvId>, auto: bool, cx: &mut App) {
        self.environments.update(cx, |store, cx| {
            let env = env.filter(|e| *e != store.main);
            if store.draft_host != env || store.auto_balance != auto {
                store.draft_host = env;
                store.auto_balance = auto;
                cx.notify();
            }
        });
        self.sync_view_env(cx);
    }
}
