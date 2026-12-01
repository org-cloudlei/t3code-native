//! The Workflows page (`components/workflows/WorkflowsPage.tsx`, `routes/_chat.workflows.tsx`):
//! one environment's workflow runs, the picked run told as a feed, what the run touched open
//! beside it, and the files that define the workflows. Only environments with Workflows on in
//! Labs count (`useWorkflowEnvironmentIds`).

mod definitions;
mod feed;
mod pane;
mod parts;
mod runs;

use crate::environment::EnvId;
use crate::i18n::{t, t_with};
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::model::workflows::{
    self as model, ChangeResult, DefinitionFiles, Detail, PaneState, PaneTab, RefreshKey, Search,
    Snapshot,
};
use crate::state::{Page, Route, Stores, Toast};
use crate::ui::chrome;
use crate::ui::settings::Pane;
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use parts::{Look, Size};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// `navigate({ to: "/workflows", search: { env, run } })`: the run on its environment, as the
/// chat's "Step of the workflow run" divider opens it. `environment_id` is the server's own id.
pub fn open_run(environment_id: Option<String>, run_id: &str, cx: &mut App) {
    let stores = Stores::get(cx);
    let env = environment_id.map(|id| env_key(&stores, &id, cx));
    let search = Search::of_run(env.as_deref(), run_id);
    stores.navigate(route(search), cx);
}

/// `/workflows`, as the command palette opens it.
pub fn open(cx: &mut App) {
    Stores::get(cx).navigate(route(Search::default()), cx);
}

fn route(search: Search) -> Route {
    Route::Page(Page::Workflows(search.intern()))
}

/// The `EnvId` an address names for a server's environment id: this app's own server is
/// `primary`.
fn env_key(stores: &Stores, id: &str, cx: &App) -> String {
    let environments = stores.environments.read(cx);
    if id == EnvId::primary().as_str() || environments.primary_id.as_deref() == Some(id) {
        EnvId::primary().as_str().to_owned()
    } else {
        id.to_owned()
    }
}

fn workflows_enabled(stores: &Stores, env: &EnvId, cx: &App) -> bool {
    stores
        .environments
        .read(cx)
        .configs
        .get(env)
        .is_some_and(|config| {
            config.read(cx).config.settings.get("workflowsEnabled") == Some(&Value::Bool(true))
        })
}

/// `useConnectedEnvironmentIds`.
fn connected_ids(stores: &Stores, cx: &App) -> Vec<EnvId> {
    stores
        .environment_views(cx)
        .into_iter()
        .filter(|view| view.connected())
        .map(|view| view.id)
        .collect()
}

/// `useWorkflowEnvironmentIds`: the connected environments whose server has workflows on.
pub fn environment_ids(stores: &Stores, cx: &App) -> Vec<EnvId> {
    connected_ids(stores, cx)
        .into_iter()
        .filter(|env| workflows_enabled(stores, env, cx))
        .collect()
}

pub enum WorkflowsEvent {
    OpenSettings(Pane),
}

impl EventEmitter<WorkflowsEvent> for WorkflowsView {}

/// One environment's `workflows.subscribe` with `changes`, merged frame by frame.
struct Live {
    key: String,
    snapshot: Option<Rc<Snapshot>>,
    /// Goes up with every frame: what a run under way is read again on.
    revision: u64,
}

#[derive(Default)]
struct DetailSlot {
    detail: Option<Rc<Detail>>,
    error: Option<String>,
    /// What the last read was asked on (`workflowRunRefreshKey`).
    asked: Option<Option<RefreshKey>>,
    request: u64,
}

#[derive(Default)]
struct DefinitionsSlot {
    files: Option<Rc<DefinitionFiles>>,
    error: Option<String>,
    asked: Option<Option<u64>>,
    request: u64,
}

/// `useEnvironmentSessionId` and the session's grants, for "You said" and the disabled buttons.
#[derive(Clone, Default)]
struct Session {
    id: Option<String>,
    grants: Option<Vec<String>>,
}

impl Session {
    /// The server stays authoritative: until the session says otherwise, the buttons are live.
    fn may(&self, scope: &str) -> bool {
        self.grants
            .as_ref()
            .is_none_or(|grants| grants.iter().any(|g| g == scope))
    }
}

/// `WorkflowRunsView`'s own state, which starts over on another environment.
#[derive(Default)]
struct RunsUi {
    env: Option<EnvId>,
    picked_tab: Option<model::ListTab>,
    workflow: String,
    show_skipped: bool,
}

/// What the page's layout computes from the address and the environments.
#[derive(Clone)]
struct PageState {
    /// The environments with workflows on, as (id, label).
    connected: Vec<(EnvId, String)>,
    asked: Option<EnvId>,
    turned_off: bool,
    environment: Option<EnvId>,
    /// The label of an environment the address names while it is not connected.
    away: Option<String>,
    editing: bool,
    file_env: Option<EnvId>,
    pane: PaneState,
}

/// The kind picked for what needs you (`t3code:workflows:question-kind`), kept on this device.
const QUESTION_KIND_KEY: &str = "t3code:workflows:question-kind";
/// Never a kind: questions of no kind are filtered by the empty kind.
pub(super) const EVERY_KIND: &str = "*";

pub struct WorkflowsView {
    stores: Stores,
    pub focus: FocusHandle,
    shown: bool,
    search: Search,
    live: HashMap<EnvId, Live>,
    details: HashMap<(EnvId, String), DetailSlot>,
    definitions: HashMap<EnvId, DefinitionsSlot>,
    sessions: HashMap<EnvId, Session>,
    runs: RunsUi,
    picked_kind: String,
    feed: feed::FeedUi,
    defs: definitions::DefsUi,
    pane: pane::PaneUi,
    /// The feed column's last laid-out width, for its `@2xl/feed` container query.
    feed_width: Rc<std::cell::Cell<f32>>,
    list_scroll: ScrollHandle,
    feed_scroll: ScrollHandle,
    tick_fast: bool,
    _tick: Option<Task<()>>,
    config_watch: Vec<(EntityId, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl WorkflowsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![
            cx.observe(&stores.nav, |this, nav, cx| {
                let search = match nav.read(cx).view() {
                    Route::Page(Page::Workflows(search)) => Some((*search).clone()),
                    _ => None,
                };
                match search {
                    Some(search) => {
                        this.shown = true;
                        if search != this.search {
                            this.search = search;
                        }
                        cx.notify();
                    }
                    None if this.shown => this.leave(cx),
                    None => {}
                }
            }),
            cx.observe(&stores.streams, |this, _, cx| this.read_streams(cx)),
            cx.observe(&stores.environments, |this, _, cx| {
                this.watch_configs(cx);
                cx.notify()
            }),
            cx.observe(&stores.shell, |this, _, cx| {
                if this.shown {
                    cx.notify()
                }
            }),
            cx.observe(&stores.config, |this, _, cx| {
                if this.shown {
                    cx.notify()
                }
            }),
        ];
        let picked_kind = crate::model::page_prefs::read::<String>(QUESTION_KIND_KEY)
            .unwrap_or_else(|| EVERY_KIND.to_owned());
        let mut this = Self {
            stores,
            focus: cx.focus_handle(),
            shown: false,
            search: Search::default(),
            live: HashMap::new(),
            details: HashMap::new(),
            definitions: HashMap::new(),
            sessions: HashMap::new(),
            runs: RunsUi::default(),
            picked_kind,
            feed: feed::FeedUi::default(),
            defs: definitions::DefsUi::new(window, cx),
            pane: pane::PaneUi::default(),
            feed_width: Rc::new(std::cell::Cell::new(0.)),
            list_scroll: ScrollHandle::new(),
            feed_scroll: ScrollHandle::new(),
            tick_fast: false,
            _tick: None,
            config_watch: Vec::new(),
            _subscriptions: subscriptions,
        };
        this.watch_configs(cx);
        this
    }

    /// The page closed: its streams and the transcript beside a run end with it.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.shown = false;
        for live in self.live.values() {
            self.stores.client.unsubscribe(live.key.clone());
        }
        self.live.clear();
        self.details.clear();
        self.definitions.clear();
        self.sessions.clear();
        self._tick = None;
        self.pane.release(&self.stores, cx);
    }

    /// Each environment's server config says whether workflows are on there.
    fn watch_configs(&mut self, cx: &mut Context<Self>) {
        let configs: Vec<Entity<crate::state::ConfigStore>> = self
            .stores
            .environments
            .read(cx)
            .configs
            .values()
            .cloned()
            .collect();
        let ids: Vec<EntityId> = configs.iter().map(Entity::entity_id).collect();
        self.config_watch.retain(|(id, _)| ids.contains(id));
        for config in configs {
            let id = config.entity_id();
            if self.config_watch.iter().any(|(held, _)| *held == id) {
                continue;
            }
            let subscription = cx.observe(&config, |this, _, cx| {
                if this.shown {
                    cx.notify()
                }
            });
            self.config_watch.push((id, subscription));
        }
    }

    // --- Data -------------------------------------------------------------------------------

    /// Subscribes to `envs`' live lists and ends the others.
    fn keep_live(&mut self, envs: &[EnvId], cx: &mut Context<Self>) {
        let gone: Vec<EnvId> = self
            .live
            .keys()
            .filter(|env| !envs.contains(env))
            .cloned()
            .collect();
        for env in gone {
            if let Some(live) = self.live.remove(&env) {
                self.stores.client.unsubscribe(live.key);
            }
        }
        for env in envs {
            if self.live.contains_key(env) {
                continue;
            }
            let key = format!("workflows:live:{env}");
            // Asks for what changed after the first list; an older server sends whole lists.
            self.stores.client.on(env).subscribe(
                key.clone(),
                "workflows.subscribe",
                json!({"changes": true}),
            );
            self.live.insert(
                env.clone(),
                Live {
                    key,
                    snapshot: None,
                    revision: 0,
                },
            );
        }
        // A frame can land before the page next renders.
        self.read_streams(cx);
    }

    /// Takes each live list's newest frame out of the stream store and merges it.
    fn read_streams(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<(EnvId, String)> = self
            .live
            .iter()
            .map(|(env, live)| (env.clone(), live.key.clone()))
            .collect();
        let mut changed = false;
        for (env, key) in keys {
            if !self.stores.streams.read(cx).items.contains_key(&key) {
                continue;
            }
            let Some(item) = self
                .stores
                .streams
                .update(cx, |store, _| store.items.remove(&key))
            else {
                continue;
            };
            if let Some(live) = self.live.get_mut(&env) {
                live.snapshot = Some(Rc::new(model::apply_update(
                    live.snapshot.as_deref(),
                    &item,
                )));
                live.revision += 1;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn snapshot(&self, env: &EnvId) -> Option<Rc<Snapshot>> {
        self.live.get(env).and_then(|live| live.snapshot.clone())
    }

    /// `serverEnvironment.workflowRun`: read on opening, and again whenever its refresh key moves
    /// until the run has ended.
    fn ensure_detail(&mut self, env: &EnvId, run_id: &str, cx: &mut Context<Self>) {
        let key = self.live.get(env).and_then(|live| {
            Some(model::run_refresh_key(
                live.snapshot.as_ref()?,
                live.revision,
                run_id,
            ))
        });
        let slot = self
            .details
            .entry((env.clone(), run_id.to_owned()))
            .or_default();
        if slot.asked.as_ref() == Some(&key) || slot.detail.as_ref().is_some_and(|d| d.is_final()) {
            return;
        }
        slot.asked = Some(key);
        slot.request += 1;
        let request = slot.request;
        let reply = self
            .stores
            .client
            .on(env)
            .call_with_reply("workflows.get", json!({"runId": run_id}));
        let target = (env.clone(), run_id.to_owned());
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let Some(slot) = this.details.get_mut(&target) else {
                    return;
                };
                if slot.request != request {
                    return;
                }
                match result {
                    Ok(Ok(value)) => {
                        slot.detail = Some(Rc::new(Detail::parse(&value)));
                        slot.error = None;
                    }
                    Ok(Err(error)) => slot.error = Some(error),
                    Err(_) => slot.error = Some("The server did not answer.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn detail(&self, env: &EnvId, run_id: &str) -> Option<&DetailSlot> {
        self.details.get(&(env.clone(), run_id.to_owned()))
    }

    /// `serverEnvironment.workflowDefinition`: read again whenever the server loads the files or
    /// finds them wrong, which the live list's `definition.revision` says.
    fn ensure_definitions(&mut self, env: &EnvId, cx: &mut Context<Self>) {
        let key = self
            .snapshot(env)
            .and_then(|s| s.definition.as_ref().map(|d| d.revision));
        let slot = self.definitions.entry(env.clone()).or_default();
        if slot.asked.as_ref() == Some(&key) {
            return;
        }
        slot.asked = Some(key);
        slot.request += 1;
        let request = slot.request;
        let reply = self
            .stores
            .client
            .on(env)
            .call_with_reply("workflows.getDefinition", json!({}));
        let env = env.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let Some(slot) = this.definitions.get_mut(&env) else {
                    return;
                };
                if slot.request != request {
                    return;
                }
                match result {
                    Ok(Ok(value)) => {
                        slot.files = Some(Rc::new(DefinitionFiles::parse(&value)));
                        slot.error = None;
                    }
                    Ok(Err(error)) => slot.error = Some(error),
                    Err(_) => slot.error = Some("The server did not answer.".into()),
                }
                this.defs.files_changed(&env, slot_files(slot), cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// This client's own session on `env` (`GET /api/auth/session`).
    fn ensure_session(&mut self, env: &EnvId, cx: &mut Context<Self>) {
        if self.sessions.contains_key(env) {
            return;
        }
        self.sessions.insert(env.clone(), Session::default());
        let reply = self
            .stores
            .client
            .on(env)
            .http("GET", "/api/auth/session", None);
        let env = env.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let Ok(Ok(value)) = result else { return };
                let strings = |key: &str| {
                    value.get(key).and_then(Value::as_array).map(|list| {
                        list.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
                };
                this.sessions.insert(
                    env,
                    Session {
                        id: value
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        grants: strings("permissions").or_else(|| strings("scopes")),
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn session(&self, env: &EnvId) -> Session {
        self.sessions.get(env).cloned().unwrap_or_default()
    }

    /// One run command (`workflows.answer`, `.resume`, `.cancel`); a failure says so in a toast
    /// titled `failure`.
    fn command(
        &mut self,
        env: &EnvId,
        tag: &'static str,
        input: Value,
        failure: String,
        done: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let reply = self.stores.client.on(env).call_with_reply(tag, input);
        let stores = self.stores.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let ok = matches!(result, Ok(Ok(_)));
            if let Ok(Err(error)) = result {
                let toast = Toast::error(failure).error_description(error);
                cx.update(|cx| stores.show_toast(toast, cx));
            }
            let _ = this.update(cx, |this, cx| {
                done(this, ok, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// `workflows.saveDefinition` / `workflows.deleteDefinition`.
    fn change_definition(
        &mut self,
        env: &EnvId,
        tag: &'static str,
        input: Value,
        done: impl FnOnce(&mut Self, Result<ChangeResult, String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let reply = self.stores.client.on(env).call_with_reply(tag, input);
        cx.spawn(async move |this, cx| {
            let result = match reply.recv().await {
                Ok(Ok(value)) => Ok(ChangeResult::parse(&value)),
                Ok(Err(error)) => Err(error),
                Err(_) => Err("The server did not answer.".into()),
            };
            let _ = this.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The clock the page is told by: to the second while the run shown is under way, to the
    /// minute otherwise.
    fn ensure_tick(&mut self, fast: bool, cx: &mut Context<Self>) {
        if self._tick.is_some() && self.tick_fast == fast {
            return;
        }
        self.tick_fast = fast;
        let period = Duration::from_secs(if fast { 1 } else { 60 });
        self._tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(period).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
    }

    // --- Navigation ---------------------------------------------------------------------------

    /// `navigate({ replace: true })`: within a level of the page.
    fn select(&self, next: Search, cx: &mut App) {
        self.stores.replace(route(next), cx);
    }

    /// A level of the page, which Back steps out of again.
    fn go(&self, next: Search, cx: &mut App) {
        self.stores.navigate(route(next), cx);
    }

    fn page_state(&self, cx: &App) -> PageState {
        let views = self.stores.environment_views(cx);
        let label = |env: &EnvId| views.iter().find(|v| &v.id == env).map(|v| v.label.clone());
        let connected_ids: Vec<EnvId> = views
            .iter()
            .filter(|v| v.connected())
            .map(|v| v.id.clone())
            .collect();
        let workflow_ids: Vec<EnvId> = connected_ids
            .iter()
            .filter(|env| workflows_enabled(&self.stores, env, cx))
            .cloned()
            .collect();
        // Only servers with workflows on can be picked; a connected one with them off says so.
        let connected: Vec<(EnvId, String)> = views
            .iter()
            .filter(|v| workflow_ids.contains(&v.id))
            .map(|v| (v.id.clone(), v.label.clone()))
            .collect();
        let asked = self.search.env.as_deref().map(EnvId::new);
        let turned_off = match &asked {
            None => workflow_ids.is_empty() && !connected_ids.is_empty(),
            Some(asked) => connected_ids.contains(asked) && !workflow_ids.contains(asked),
        };
        let primary = self.stores.main_env(cx);
        // An environment the address names is kept while it is away: its run and file mean
        // nothing on another server.
        let environment = match &asked {
            Some(asked) => connected
                .iter()
                .find(|(id, _)| id == asked)
                .map(|(id, _)| id.clone()),
            None => connected
                .iter()
                .find(|(id, _)| *id == primary)
                .or(connected.first())
                .map(|(id, _)| id.clone()),
        };
        let away = match &asked {
            Some(asked) if environment.is_none() && !turned_off => {
                Some(label(asked).unwrap_or_else(|| asked.as_str().to_owned()))
            }
            _ => None,
        };
        let editing = self.search.editing();
        // An open file stays open while its environment is away, so a draft in it is not lost.
        let file_env = environment.clone().or_else(|| {
            (self.search.file.is_some() && !turned_off)
                .then(|| asked.clone())
                .flatten()
        });
        let pane = if environment.is_none() || editing {
            PaneState::default()
        } else {
            self.search.pane.clone()
        };
        PageState {
            connected,
            asked,
            turned_off,
            environment,
            away,
            editing,
            file_env,
            pane,
        }
    }

    /// The address with the environment it pins: a run or file always names its server.
    fn pinned(&self, page: &PageState) -> Search {
        Search {
            env: page
                .environment
                .as_ref()
                .map(|env| env.as_str().to_owned())
                .or_else(|| self.search.env.clone()),
            ..Search::default()
        }
    }

    /// The run stays in the address, so the breadcrumb back to the runs reopens it.
    fn open_definitions(&self, page: &PageState, file: Option<String>, cx: &mut App) {
        self.go(
            Search {
                run: self.search.run.clone(),
                definitions: true,
                file,
                ..self.pinned(page)
            },
            cx,
        );
    }

    /// Opening something beside a run pins that run; a tab of another run's starts its own pane.
    fn toggle_pane(&self, page: &PageState, run_id: &str, tab: PaneTab, cx: &mut App) {
        let base = if self.search.run.as_deref() == Some(run_id) {
            page.pane.clone()
        } else {
            PaneState::default()
        };
        self.select(
            Search {
                run: Some(run_id.to_owned()),
                pane: base.toggle(tab),
                ..self.pinned(page)
            },
            cx,
        );
    }

    fn set_pane(&self, page: &PageState, pane: PaneState, cx: &mut App) {
        self.select(
            Search {
                run: self.search.run.clone(),
                pane,
                ..self.pinned(page)
            },
            cx,
        );
    }

    fn open_labs(&mut self, cx: &mut Context<Self>) {
        cx.emit(WorkflowsEvent::OpenSettings(Pane::Labs));
    }

    // --- Layout -------------------------------------------------------------------------------

    fn render_header(
        &mut self,
        page: &PageState,
        pane_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let editing = page.editing;
        let crumb = |id: &'static str, label: &str, current: bool, mono: bool, cx: &App| {
            let theme = cx.theme();
            let foreground = theme.foreground;
            div()
                .id(id)
                .min_w_0()
                .truncate()
                .when(mono, |d| d.font_family(theme.mono_font_family.clone()))
                .text_color(if current {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .when(!current, |d| {
                    d.flex_none()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(foreground))
                })
                .child(label.to_owned())
        };
        let separator = || {
            div()
                .flex_none()
                .text_color(crate::theme::extra(cx).icon_muted)
                .child("/")
        };
        let mut breadcrumb = h_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .tw_sm()
            .font_weight(FontWeight::MEDIUM);
        let back_to_runs = {
            let next = Search {
                run: self.search.run.clone(),
                ..self.pinned(page)
            };
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                let next = next.clone();
                this.leave_editor(window, cx, move |this, cx| this.go(next.clone(), cx));
            })
        };
        breadcrumb = breadcrumb.child(
            crumb("workflows-crumb", &t_jsx("Workflows"), !editing, false, cx)
                .when(editing, |d| d.on_click(back_to_runs)),
        );
        if editing {
            let page_for = page.clone();
            breadcrumb = breadcrumb.child(separator()).child(
                crumb(
                    "workflows-crumb-definitions",
                    &t_jsx_ctx("Definitions", "workflow definition files"),
                    self.search.file.is_none(),
                    false,
                    cx,
                )
                .when(self.search.file.is_some(), |d| {
                    d.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let page = page_for.clone();
                        this.leave_editor(window, cx, move |this, cx| {
                            this.open_definitions(&page, None, cx)
                        });
                    }))
                }),
            );
        }
        if let Some(file) = self.search.file.clone() {
            breadcrumb = breadcrumb.child(separator()).child(
                div()
                    .flex_1()
                    .min_w(px(40.))
                    .child(crumb("workflows-crumb-file", &file, true, true, cx))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.file_menu(event.position, window, cx)
                        }),
                    ),
            );
        }
        let show_select = (page.connected.len() > 1 && page.environment.is_some())
            || ((page.away.is_some() || page.turned_off) && !page.connected.is_empty());
        let select = show_select.then(|| {
            let label = |env: &EnvId| {
                page.connected
                    .iter()
                    .find(|(id, _)| id == env)
                    .map(|(_, l)| l.clone())
            };
            let views = self.stores.environment_views(cx);
            let shown = page
                .away
                .clone()
                .or_else(|| {
                    page.turned_off
                        .then(|| {
                            page.asked
                                .as_ref()
                                .and_then(|a| views.iter().find(|v| &v.id == a))
                                .map(|v| v.label.clone())
                        })
                        .flatten()
                })
                .or_else(|| page.environment.as_ref().and_then(label))
                .or_else(|| page.environment.as_ref().map(|e| e.as_str().to_owned()))
                .unwrap_or_default();
            let current = page
                .environment
                .as_ref()
                .or(page.asked.as_ref())
                .map(|e| e.as_str().to_owned())
                .unwrap_or_default();
            let items: Vec<(String, parts::Row)> = page
                .connected
                .iter()
                .map(|(id, label)| {
                    let label = label.clone();
                    let row: parts::Row =
                        Rc::new(move |_| div().child(label.clone()).into_any_element());
                    (id.as_str().to_owned(), row)
                })
                .collect();
            let view = cx.entity().downgrade();
            parts::select(
                "workflows-environment",
                shown,
                items,
                &current,
                true,
                move |value, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let next = Search {
                            env: Some(value.clone()),
                            ..Search::default()
                        };
                        this.leave_editor(window, cx, move |this, cx| {
                            this.select(next.clone(), cx)
                        });
                    });
                },
                cx,
            )
        });
        let file_actions = self
            .search
            .file
            .is_some()
            .then(|| self.render_file_actions(page, window, cx));
        let definitions = (page.environment.is_some() && !editing).then(|| {
            let page = page.clone();
            parts::button(
                "workflows-definitions",
                Some(parts::file_code_icon()),
                t_jsx_ctx("Definitions", "workflow definition files"),
                Look::Outline,
                Size::Sm,
                true,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_definitions(&page, None, cx)))
        });
        chrome::drag_area(h_flex().id("workflows-header"))
            .h(px(chrome::top_bar()))
            .flex_none()
            .gap_3()
            .pl_5()
            .pr(px(if pane_open {
                20.
            } else {
                chrome::CONTROLS_RIGHT
            }))
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(breadcrumb.block_mouse_except_scroll())
            .children(select.map(|s| div().child(s).block_mouse_except_scroll()))
            .children(file_actions.map(|a| {
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(a)
                    .block_mouse_except_scroll()
            }))
            .children(definitions.map(|b| b.block_mouse_except_scroll()))
            .into_any_element()
    }

    fn render_body(
        &mut self,
        page: &PageState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let (true, Some(env)) = (page.editing, page.file_env.clone()) {
            return self.render_definitions(page, &env, window, cx);
        }
        if let Some(away) = &page.away {
            return parts::empty(
                t_with("{name} is not connected", &[("name", away)]),
                vec![(
                    t("Its workflows show again when it reconnects. Pick another environment to see its runs."),
                    None,
                )],
                window,
                cx,
            );
        }
        if page.turned_off {
            let view = cx.entity().downgrade();
            let labs: parts::Link = Rc::new(move |_, cx| {
                let _ = view.update(cx, |this, cx| this.open_labs(cx));
            });
            return parts::empty(
                t("Workflows are off"),
                parts::rich_links(
                    "Turn them on for this server in <Link>Settings → Labs</Link>.",
                    &[],
                    vec![labs],
                ),
                window,
                cx,
            );
        }
        let Some(env) = page.environment.clone() else {
            return parts::empty(
                t("No environment connected"),
                vec![(
                    t("Connect an environment to see its workflow runs."),
                    None,
                )],
                window,
                cx,
            );
        };
        self.render_runs(page, &env, window, cx)
    }
}

fn slot_files(slot: &DefinitionsSlot) -> Option<Rc<DefinitionFiles>> {
    slot.files.clone()
}

impl Focusable for WorkflowsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WorkflowsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = self.page_state(cx);
        let wanted: Vec<EnvId> = page
            .environment
            .iter()
            .chain(page.file_env.iter().filter(|_| page.editing))
            .cloned()
            .collect();
        if self.shown {
            self.keep_live(&wanted, cx);
        }
        if self.runs.env != page.environment {
            self.runs = RunsUi {
                env: page.environment.clone(),
                ..RunsUi::default()
            };
        }
        let viewport = window.viewport_size().width;
        let md = viewport >= px(768.);
        let pane_open = page.pane.is_open();
        let main = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(theme.background)
            // Below md there is room for one thing, and an open pane is that thing.
            .when(pane_open && !md, |d| d.hidden())
            .child(self.render_header(&page, pane_open, window, cx))
            .child(self.render_body(&page, window, cx));
        let aside = page
            .environment
            .clone()
            .filter(|_| pane_open)
            .map(|env| self.render_pane(&page, &env, md, window, cx));
        if aside.is_none() {
            self.pane.release(&self.stores, cx);
        }
        div()
            .id("workflows-page")
            .flex()
            .flex_row()
            .key_context("Workflows")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(main)
            .children(aside)
    }
}
