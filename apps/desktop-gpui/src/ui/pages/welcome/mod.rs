//! The Welcome page (`components/onboarding/WelcomePage.tsx`, `routes/welcome.tsx`) and the
//! first-run gate that opens it by itself (`components/onboarding/FirstRunGate.tsx`).
//!
//! The page sets up the one computer this client runs: its agents, the projects found in agent
//! history, and Start. It is a full-window route without the sidebar (`AppSidebarLayout
//! showSidebar={!isWelcome}`). The gate holds the app back while the first workspace evidence
//! arrives, opens the page on an empty first launch, and Start records `onboardingCompletedAt`.

pub(crate) mod icons;

use crate::model::config::Provider;
use crate::model::welcome::{
    self as model, AgentState, Agents, Candidate, Decision, GateEvidence, GateState, ScanResult,
    Selection, ServerWelcome,
};
use crate::i18n::{t, t_ctx, t_parts, t_text, t_with};
use crate::state::{Connection, Page, Route, Stores, Toast};
use crate::i18n::t_jsx;
use crate::ui::chrome;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::Pane;
use crate::ui::settings::providers::add_dialog::{AddStart, DialogHost, HostHooks};
use crate::ui::terminal::{self, TerminalView};
use crate::ui::tracked::{TIGHT, tracked};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use icons::{agent_icon, agent_icon_fill, checkbox_glyph};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

/// The `subscribeServerLifecycle` stream, whose `welcome` event says how the server bootstrapped.
const LIFECYCLE_KEY: &str = "server-lifecycle";
/// `FIRST_RUN_DECISION_TIMEOUT_MS`.
const DECISION_TIMEOUT: Duration = Duration::from_secs(4);
/// `waitForProject`'s timeout.
const PROJECT_TIMEOUT: Duration = Duration::from_secs(10);
/// `AGENT_ONBOARDING_THREAD_ID`: the thread the setup terminals belong to.
const SETUP_THREAD: &str = "onboarding-agent-setup";
const PRIVACY_POLICY_URL: &str = "https://t3.codes/privacy-policy";
fn scan_limit_message() -> String {
    t("Scan limit reached. Some projects or conversations may be missing.")
}
/// `max-w-3xl`.
const COLUMN_MAX: f32 = 768.;
/// Tailwind's `sm` breakpoint, where the bands put their label beside their rows.
const SM: f32 = 640.;

pub enum WelcomeEvent {
    /// A row's Settings link (`/settings/providers`).
    OpenSettings(Pane),
    /// What [`WelcomeView::screen`] says changed.
    GateChanged,
}

impl EventEmitter<WelcomeEvent> for WelcomeView {}

/// What the window shows while the gate decides (`FirstRunGate`'s render).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    App,
    /// `decision === "pending"`: nothing, until the evidence arrives.
    Blank,
    /// `FirstRunRecovery reason="connection"`, after four seconds without a decision.
    Recovery,
}

/// One `agentSessions.scan` for the computer (`useProjectScans`).
#[derive(Default)]
struct Scan {
    data: Option<ScanResult>,
    error: Option<String>,
    pending: bool,
    request: u64,
}

/// `useProjectImport`'s refs: what earlier runs did, so a second Start resumes.
#[derive(Default)]
struct ImportRun {
    warning: String,
    imported_threads: HashMap<String, usize>,
    imported_projects: HashMap<String, String>,
    with_history: HashMap<String, String>,
    last_selection: Vec<String>,
    attempts: HashMap<String, (String, String)>,
}

/// `AgentInstallTerminal`'s setup step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalStep {
    Preparing,
    Ready,
    OpenFailed,
    WriteFailed,
}

/// The install or sign-in terminal for Claude Code or Codex.
struct SetupTerminal {
    instance_id: String,
    command: String,
    cwd: String,
    terminal_id: String,
    step: TerminalStep,
    view: Option<Entity<TerminalView>>,
    attempt: u64,
    /// The typed command started; its exit is the signal to check the agent again.
    running: bool,
}

/// The page's own state, reset each time the route opens (the web remounts it).
struct PageState {
    environment_id: String,
    scan_requested: bool,
    scan: Scan,
    selection: Option<Selection>,
    importing: bool,
    finishing: bool,
    /// Starting before the project list loads keeps saved picks.
    keep_choices: bool,
    more_open: Option<bool>,
    include_usage: bool,
    reviewing: bool,
    /// Repository groups start open; these were closed.
    closed_groups: HashSet<String>,
    other_open: bool,
    run: ImportRun,
    /// Bumped as the page opens and closes, so an import still running drops its results.
    generation: u64,
    terminal: Option<SetupTerminal>,
    /// The Codex instance whose setup card is open, and its last status while it is relisted.
    codex_setup: Option<String>,
    last_codex: Option<Provider>,
    /// "Use existing CLI" opens the CLI's terminal once Codex has checked the CLI.
    cli_terminal_for: Option<String>,
    /// `ManagedCodexSetup presentation="onboarding"` while Codex uses ChatGPT's runtime.
    codex_managed: Option<Entity<crate::ui::settings::providers::codex::CodexSetup>>,
}

impl PageState {
    fn new(environment_id: String, generation: u64) -> Self {
        Self {
            environment_id,
            scan_requested: false,
            scan: Scan::default(),
            selection: None,
            importing: false,
            finishing: false,
            keep_choices: false,
            more_open: None,
            include_usage: true,
            reviewing: false,
            closed_groups: HashSet::new(),
            other_open: false,
            run: ImportRun::default(),
            generation,
            terminal: None,
            codex_setup: None,
            last_codex: None,
            cli_terminal_for: None,
            codex_managed: None,
        }
    }
}

pub struct WelcomeView {
    stores: Stores,
    pub focus: FocusHandle,
    scroll: ScrollHandle,
    review_scroll: ScrollHandle,
    open: bool,
    page: PageState,
    gate: GateState,
    gate_timer: Option<Task<()>>,
    gate_navigated: bool,
    connected: bool,
    connected_once: bool,
    bootstrapped: bool,
    server_welcome: Option<ServerWelcome>,
    /// `waitForProject`: the project Start lands in, once the shell has it.
    waiting: Option<(String, async_channel::Sender<bool>)>,
    /// Add provider, from the ACP Registry's Browse.
    provider_dialogs: DialogHost,
    _subscriptions: Vec<Subscription>,
}

fn environment_id(stores: &Stores, cx: &App) -> String {
    stores
        .config
        .read(cx)
        .config
        .raw
        .pointer("/environment/environmentId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn onboarding_completed(stores: &Stores, cx: &App) -> bool {
    stores
        .prefs
        .read(cx)
        .prefs
        .client
        .get("onboardingCompletedAt")
        .is_some_and(Value::is_string)
}

/// `completeOnboarding`: setup is done on this device.
fn complete_onboarding(stores: &Stores, cx: &mut App) {
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    stores.prefs.update(cx, |store, cx| {
        store.update(|prefs| {
            prefs.client.insert("onboardingCompletedAt".into(), json!(at));
        }, cx)
    });
}

/// An RPC's failure as the toast and row copy show it.
fn error_text(error: &str) -> String {
    crate::model::vcs::error_message(error)
}

impl WelcomeView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        stores
            .client
            .subscribe(LIFECYCLE_KEY, "subscribeServerLifecycle", json!({}));
        let subscriptions = vec![
            cx.observe(&stores.shell, |this, shell, cx| {
                let connected = shell.read(cx).connection == Connection::Connected;
                // The first shell item after connecting is the snapshot.
                if connected && this.connected {
                    this.bootstrapped = true;
                }
                if connected && !this.connected_once {
                    this.connected_once = true;
                    cx.emit(WelcomeEvent::GateChanged);
                }
                this.connected = connected;
                this.project_arrived(cx);
                this.evaluate_gate(cx);
                // The shell streams while agents run; a closed page has nothing to redraw.
                if this.open {
                    cx.notify();
                }
            }),
            cx.observe_in(&stores.config, window, |this, _, window, cx| {
                this.evaluate_gate(cx);
                if this.open {
                    this.follow_cli(window, cx);
                    cx.notify();
                }
            }),
            cx.observe(&stores.terminals, |this, terminals, cx| {
                let Some(terminal) = this.page.terminal.as_mut() else { return };
                let running = terminals
                    .read(cx)
                    .metadata
                    .summary(SETUP_THREAD, &terminal.terminal_id)
                    .is_some_and(|t| t.has_running_subprocess);
                if running {
                    terminal.running = true;
                } else if terminal.running {
                    terminal.running = false;
                    let id = terminal.instance_id.clone();
                    this.refresh_providers(Some(&id), cx);
                }
            }),
            cx.observe(&stores.prefs, |this, _, cx| this.evaluate_gate(cx)),
            cx.observe(&stores.streams, |this, streams, cx| {
                let item = streams.read(cx).items.get(LIFECYCLE_KEY);
                if let Some(item) = item.filter(|i| i.get("type").and_then(Value::as_str) == Some("welcome")) {
                    let welcome = crate::model::decode::<ServerWelcome>(item.get("payload"));
                    if welcome.is_some() && welcome != this.server_welcome {
                        this.server_welcome = welcome;
                        this.evaluate_gate(cx);
                    }
                }
            }),
            cx.observe_in(&stores.nav, window, |this, nav, _, cx| {
                let shown = match nav.read(cx).view() {
                    Route::Page(Page::Welcome { review_projects }) => Some(*review_projects),
                    _ => None,
                };
                match (this.open, shown) {
                    (false, Some(review)) => this.open_page(review, cx),
                    (true, None) => this.close_page(cx),
                    _ => {}
                }
                this.evaluate_gate(cx);
            }),
        ];
        let completed = onboarding_completed(&stores, cx);
        let shell = stores.shell.read(cx);
        let connected = shell.connection == Connection::Connected;
        let bootstrapped = connected
            && (shell.shell.sequence > 0 || !shell.shell.projects.is_empty() || !shell.shell.threads.is_empty());
        let mut this = Self {
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            review_scroll: ScrollHandle::new(),
            open: false,
            page: PageState::new(String::new(), 0),
            gate: GateState {
                decision: if completed {
                    Decision::App
                } else {
                    Decision::Pending
                },
                stalled: false,
            },
            gate_timer: None,
            gate_navigated: false,
            connected,
            connected_once: connected,
            bootstrapped,
            server_welcome: None,
            waiting: None,
            provider_dialogs: DialogHost::default(),
            stores,
            _subscriptions: subscriptions,
        };
        this.evaluate_gate(cx);
        this
    }

    /// What the window shows outside the Welcome route while the gate decides.
    pub fn screen(&self) -> Screen {
        match self.gate.decision {
            Decision::Pending if self.connected_once => {
                if self.gate.stalled {
                    Screen::Recovery
                } else {
                    Screen::Blank
                }
            }
            _ => Screen::App,
        }
    }

    /// `resolveFirstRunDecision` on the latest evidence, and what follows from it.
    fn evaluate_gate(&mut self, cx: &mut Context<Self>) {
        // `enabled`: the gate starts once this client reaches its server.
        if !self.connected_once {
            return;
        }
        let completed = onboarding_completed(&self.stores, cx);
        // Once setup is done the gate stays open for good.
        if completed && self.gate.decision == Decision::App {
            self.gate_timer = None;
            return;
        }
        let (decision, persist) = {
            let shell = &self.stores.shell.read(cx).shell;
            let config = &self.stores.config.read(cx).config;
            let cwd = config.raw.get("cwd").and_then(Value::as_str);
            let fresh = shell.threads.len() <= 1
                && model::is_fresh_workspace(self.server_welcome.as_ref(), cwd, &shell.projects, &shell.threads);
            model::resolve_decision(&GateEvidence {
                completed,
                bootstrapped: self.bootstrapped,
                provenance: self
                    .server_welcome
                    .as_ref()
                    .is_some_and(|w| w.bootstrap_status.as_deref() != Some("pending")),
                config: !config.raw.is_null(),
                fresh,
                projects: shell.projects.len(),
                threads: shell.threads.len(),
            })
        };
        let next = model::with_evidence(self.gate, decision);
        if next != self.gate {
            self.gate = next;
            cx.emit(WelcomeEvent::GateChanged);
        }
        if self.gate.decision != Decision::Wizard && persist && !completed {
            complete_onboarding(&self.stores, cx);
        }
        if self.gate.decision != Decision::Pending {
            self.gate_timer = None;
        } else if self.gate_timer.is_none() && !self.gate.stalled {
            self.gate_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DECISION_TIMEOUT).await;
                let _ = this.update(cx, |this, cx| {
                    this.gate = model::with_timeout(this.gate);
                    cx.emit(WelcomeEvent::GateChanged);
                });
            }));
        }
        // Setup opens by itself only from the home route: a link elsewhere opens as asked, so
        // setup can never lock a user out of the app.
        let home = {
            let nav = self.stores.nav.read(cx);
            nav.route == (Route::Draft { project_id: None }) && !nav.can_go_back()
        };
        if self.gate.decision == Decision::Wizard && !self.gate_navigated && home {
            self.gate_navigated = true;
            let stores = self.stores.clone();
            cx.defer(move |cx| {
                stores.replace(Route::Page(Page::Welcome { review_projects: false }), cx)
            });
        }
    }

    /// `FirstRunRecovery`'s Reload: ask again from the start.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.gate = GateState {
            decision: Decision::Pending,
            stalled: false,
        };
        self.gate_timer = None;
        self.server_welcome = None;
        cx.emit(WelcomeEvent::GateChanged);
        self.stores.client.unsubscribe(LIFECYCLE_KEY);
        self.stores
            .client
            .subscribe(LIFECYCLE_KEY, "subscribeServerLifecycle", json!({}));
        self.evaluate_gate(cx);
        cx.notify();
    }

    fn open_page(&mut self, review_projects: bool, cx: &mut Context<Self>) {
        self.open = true;
        let environment_id = environment_id(&self.stores, cx);
        self.page = PageState::new(environment_id.clone(), self.page.generation + 1);
        let stored = self
            .stores
            .prefs
            .read(cx)
            .prefs
            .client
            .get(&model::selection_key(&environment_id))
            .and_then(|v| serde_json::from_value::<Selection>(v.clone()).ok());
        // Agent history is read only after the user asks: a saved selection or the Settings
        // import shortcut.
        self.page.scan_requested = stored.is_some() || review_projects;
        self.page.selection = stored;
        self.page.reviewing = review_projects;
        if self.page.scan_requested {
            self.refresh_scan(cx);
        }
        self.refresh_providers(None, cx);
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn close_page(&mut self, cx: &mut Context<Self>) {
        self.close_terminal(false, cx);
        self.open = false;
        self.page.generation += 1;
        self.waiting = None;
        self.stores.nav.update(cx, |nav, _| nav.hold = false);
        cx.notify();
    }

    /// The ACP Registry's Browse: Add provider with "Show more" open.
    fn open_add_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hooks = HostHooks {
            host: |this: &mut Self| &mut this.provider_dialogs,
            created: |this: &mut Self, driver, _, cx| {
                this.refresh_providers(None, cx);
                // A new Claude Code, Codex, or Pi instance can bring more history to import.
                if model::is_import_source(driver) && this.page.scan_requested {
                    this.refresh_scan(cx);
                }
            },
        };
        let restore = self.focus.clone();
        DialogHost::open_add(self, hooks, AddStart::AcpRegistry, restore, window, cx);
    }

    fn refresh_providers(&self, instance_id: Option<&str>, _: &mut Context<Self>) {
        let mut input = json!({"workspaceSnapshotsOnDemand": true});
        if let Some(id) = instance_id {
            input["instanceId"] = json!(id);
        }
        self.stores.client.call("server.refreshProviders", input);
    }

    fn refresh_scan(&mut self, cx: &mut Context<Self>) {
        let scan = &mut self.page.scan;
        scan.pending = true;
        scan.request += 1;
        let (request, generation) = (scan.request, self.page.generation);
        let reply = self.stores.client.call_with_reply("agentSessions.scan", json!({}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.page.generation != generation || this.page.scan.request != request {
                    return;
                }
                let environment_id = this.page.environment_id.clone();
                let scan = &mut this.page.scan;
                scan.pending = false;
                match result {
                    Ok(Ok(value)) => {
                        scan.data = Some(ScanResult::parse(&value, &environment_id));
                        scan.error = None;
                    }
                    Ok(Err(error)) => scan.error = Some(error_text(&error)),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `server.updateSettings` with one provider instance upserted; the reply says if it saved.
    fn persist_instance(
        &self,
        instance_id: &str,
        instance: Value,
    ) -> async_channel::Receiver<Result<Value, String>> {
        self.stores.client.call_with_reply(
            "server.updateSettings",
            json!({
                "patch": {},
                "providerInstanceMutation": {"operation": "upsert", "instanceId": instance_id, "instance": instance},
            }),
        )
    }

    fn settings(&self, cx: &App) -> Value {
        self.stores.config.read(cx).config.settings.clone()
    }

    fn agents(&self, cx: &App) -> Agents {
        let config = &self.stores.config.read(cx).config;
        let providers = (!config.raw.is_null()).then_some(config.providers.as_slice());
        model::group_agents(providers, &config.settings, &config.raw)
    }

    fn turn_on(&mut self, provider: &Provider, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        if settings.is_null() {
            return;
        }
        let instance = settings
            .pointer("/providerInstances")
            .and_then(|m| m.get(&provider.instance_id))
            .cloned()
            .unwrap_or_else(|| json!({"driver": provider.driver}));
        let reply = self.persist_instance(&provider.instance_id, model::turned_on_instance(instance));
        let (name, instance_id, driver) = (
            model::agent_name(provider),
            provider.instance_id.clone(),
            provider.driver.clone(),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(_)) => {
                    this.refresh_providers(Some(&instance_id), cx);
                    // The project scan only reads agents that are on.
                    if model::is_import_source(&driver) && this.page.scan_requested {
                        this.refresh_scan(cx);
                    }
                }
                Ok(Err(error)) => {
                    let toast = Toast::error(t_with("Could not turn on {agent}", &[("agent", &name)]))
                        .description(error_text(&error));
                    this.stores.show_toast(toast, cx);
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    /// `FindProjectsSection`'s button: read agent history, and allow usage stats if asked.
    fn find_projects(&mut self, cx: &mut Context<Self>) {
        self.page.scan_requested = true;
        self.refresh_scan(cx);
        if !self.page.include_usage {
            return;
        }
        let settings = self.settings(cx);
        if settings.is_null() {
            return;
        }
        let providers = self.stores.config.read(cx).config.providers.clone();
        let replies: Vec<_> = providers
            .iter()
            .filter(|p| p.enabled && model::is_import_source(&p.driver))
            .filter_map(|p| {
                let instance = settings.pointer("/providerInstances").and_then(|m| m.get(&p.instance_id));
                if instance.is_some_and(|i| i.get("usageAccess").is_some()) {
                    return None;
                }
                Some(self.persist_instance(
                    &p.instance_id,
                    model::with_usage_access(instance, &p.driver, "allowed"),
                ))
            })
            .collect();
        if replies.is_empty() {
            return;
        }
        let stores = self.stores.clone();
        cx.spawn(async move |_, cx| {
            let mut failed = false;
            for reply in replies {
                failed |= matches!(reply.recv().await, Ok(Err(_)));
            }
            // Discovery goes ahead either way; Usage asks again for any agent that did not save.
            if failed {
                cx.update(|cx| stores.show_toast(Toast::error(t("Could not save usage access")), cx));
            }
        })
        .detach();
    }

    // Setup terminals (`AgentInstallTerminal`).

    /// `openTerminal`: the install command for a missing CLI, else its sign-in command.
    fn open_terminal(&mut self, provider: &Provider, window: &mut Window, cx: &mut Context<Self>) {
        let config = &self.stores.config.read(cx).config;
        if !model::is_installable(&provider.driver) || config.raw.is_null() {
            return;
        }
        let os = config.raw.pointer("/environment/platform/os").and_then(Value::as_str).unwrap_or("linux");
        let command = if provider.installed {
            model::login_command(provider, &config.settings, os)
        } else {
            model::install_command(&provider.driver, os).to_owned()
        };
        let cwd = config.raw.get("cwd").and_then(Value::as_str).unwrap_or_default().to_owned();
        self.close_terminal(false, cx);
        self.page.terminal = Some(SetupTerminal {
            instance_id: provider.instance_id.clone(),
            command,
            cwd,
            terminal_id: format!("onboarding-{}-{}", provider.driver, crate::client::new_id()),
            step: TerminalStep::Preparing,
            view: None,
            attempt: 0,
            running: false,
        });
        self.start_terminal(window, cx);
    }

    /// Opens the PTY, types the command into it, and shows it once it runs.
    fn start_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal) = self.page.terminal.as_mut() else { return };
        terminal.step = TerminalStep::Preparing;
        terminal.attempt += 1;
        let (attempt, terminal_id) = (terminal.attempt, terminal.terminal_id.clone());
        let (command, cwd, instance_id) = (terminal.command.clone(), terminal.cwd.clone(), terminal.instance_id.clone());
        let stores = self.stores.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let opened = stores
                .client
                .call_with_reply(
                    "terminal.open",
                    json!({"threadId": SETUP_THREAD, "terminalId": terminal_id, "cwd": cwd, "providerInstanceId": instance_id}),
                )
                .recv()
                .await;
            let current = |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext| {
                this.read_with(cx, |this, _| {
                    this.page.terminal.as_ref().is_some_and(|t| t.attempt == attempt && t.terminal_id == terminal_id)
                })
                .unwrap_or(false)
            };
            if !current(&this, cx) {
                return;
            }
            let step = if !matches!(opened, Ok(Ok(_))) {
                TerminalStep::OpenFailed
            } else {
                let wrote = stores
                    .client
                    .call_with_reply("terminal.write", json!({"threadId": SETUP_THREAD, "terminalId": terminal_id, "data": command}))
                    .recv()
                    .await;
                if !current(&this, cx) {
                    return;
                }
                if matches!(wrote, Ok(Ok(_))) { TerminalStep::Ready } else { TerminalStep::WriteFailed }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let welcome = cx.entity().downgrade();
                let Some(terminal) = this.page.terminal.as_mut() else { return };
                terminal.step = step;
                if step != TerminalStep::OpenFailed && terminal.view.is_none() {
                    let (thread, id, cwd) = (SETUP_THREAD.to_owned(), terminal.terminal_id.clone(), terminal.cwd.clone());
                    let view = cx.new(|cx| {
                        let mut view = TerminalView::new_setup(thread, id, cwd, window, cx);
                        // `onSessionExited`: the shell leaving closes the card.
                        view.on_exit = Some(Rc::new(move |cx: &mut App| {
                            let welcome = welcome.clone();
                            cx.defer(move |cx| {
                                let _ = welcome.update(cx, |this, cx| this.close_terminal(true, cx));
                            });
                        }));
                        view
                    });
                    terminal.view = Some(view);
                    this.stores.terminals.update(cx, |store, cx| {
                        store.focus_requested = Some(terminal::SETUP.to_owned());
                        cx.notify();
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Closes the setup terminal and its PTY; `refresh` checks the agents again, as Close does.
    fn close_terminal(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let Some(terminal) = self.page.terminal.take() else { return };
        if let Some(view) = &terminal.view {
            view.update(cx, |view, cx| view.release_sessions(cx));
        }
        self.stores.client.call(
            "terminal.close",
            json!({"threadId": SETUP_THREAD, "terminalId": terminal.terminal_id, "deleteHistory": true}),
        );
        if refresh {
            self.refresh_providers(None, cx);
        }
        cx.notify();
    }

    /// `cliTerminalStep`: after "Use existing CLI", waits for Codex's own check, then opens the
    /// CLI's install or sign-in terminal, or stops.
    fn follow_cli(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.page.cli_terminal_for.clone() else { return };
        let (provider, settings) = {
            let config = &self.stores.config.read(cx).config;
            (config.provider(&id).cloned(), config.settings.clone())
        };
        let Some(provider) = provider else { return };
        let step = model::cli_terminal_step(&provider, &settings);
        if step == model::CliStep::Wait {
            return;
        }
        self.page.cli_terminal_for = None;
        if step == model::CliStep::Open {
            self.open_terminal(&provider, window, cx);
        }
    }

    /// `OnboardingCodexSetup`'s mode change: the ChatGPT runtime, or the user's own CLI.
    fn change_codex_mode(&mut self, provider: &Provider, managed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        let instance = settings
            .pointer("/providerInstances")
            .and_then(|m| m.get(&provider.instance_id))
            .cloned()
            .unwrap_or_else(|| json!({"driver": provider.driver, "config": {}}));
        let config = instance.get("config").filter(|c| c.is_object()).cloned().unwrap_or_else(|| json!({}));
        let current_managed = config.get("setupMode").and_then(Value::as_str) == Some("managed");
        self.page.cli_terminal_for = (!managed).then(|| provider.instance_id.clone());
        let unchanged = current_managed == managed && provider.enabled;
        if !unchanged {
            let mut next = instance.clone();
            let mut next_config = config;
            next_config["enabled"] = json!(true);
            next_config["setupMode"] = json!(if managed { "managed" } else { "existing" });
            next["enabled"] = json!(true);
            next["config"] = next_config;
            let reply = self.persist_instance(&provider.instance_id, next);
            cx.spawn(async move |this, cx| {
                if let Ok(Err(error)) = reply.recv().await {
                    let _ = this.update(cx, |this, cx| {
                        this.page.cli_terminal_for = None;
                        let toast = Toast::error(t("Could not save Codex setup")).description(error_text(&error));
                        this.stores.show_toast(toast, cx);
                    });
                }
            })
            .detach();
        }
        self.follow_cli(window, cx);
        cx.notify();
    }

    /// `codexCardProvider`: the Codex instance the card shows, holding its last status while a
    /// rebuild briefly drops it, or `None` once it has nothing left to set up.
    fn codex_card(&mut self, cx: &App) -> Option<Provider> {
        let id = self.page.codex_setup.clone()?;
        let config = &self.stores.config.read(cx).config;
        let listed = config.provider(&id).cloned();
        if let Some(listed) = &listed {
            self.page.last_codex = Some(listed.clone());
        }
        let provider = listed
            .clone()
            .or_else(|| self.page.last_codex.clone().filter(|p| p.instance_id == id))?;
        let open = model::codex_needs_setup(&provider, &config.settings)
            || model::agent_state(&provider, &config.settings) == AgentState::Checking;
        if !open {
            // Once the card closes, a later status change does not reopen it.
            if listed.is_some() {
                self.page.codex_setup = None;
            }
            return None;
        }
        Some(provider)
    }

    // Project import (`useProjectImport`).

    fn candidates(&self) -> &[Candidate] {
        self.page
            .scan
            .data
            .as_ref()
            .map_or(&[], |data| data.candidates.as_slice())
    }

    fn is_new(&self, candidate: &Candidate, cx: &App) -> bool {
        model::is_new(&self.stores.shell.read(cx).shell.projects, candidate)
    }

    /// Recent projects that are not projects yet: what Start picks by default.
    fn recent(&self, cx: &App) -> Vec<String> {
        let now = chrono::Utc::now().timestamp_millis();
        self.candidates()
            .iter()
            .filter(|c| model::is_recent(c, now) && self.is_new(c, cx))
            .map(|c| c.key.clone())
            .collect()
    }

    fn selected(&self, cx: &App) -> Vec<Candidate> {
        let recent = self.recent(cx);
        model::selected(self.candidates(), self.page.selection.as_ref(), &|c| recent.contains(&c.key))
            .into_iter()
            .cloned()
            .collect()
    }

    /// Stores the picks, so a visit to Settings or a restart during setup keeps them.
    fn set_selection(&mut self, selection: Option<Selection>, cx: &mut Context<Self>) {
        let key = model::selection_key(&self.page.environment_id);
        let value = selection.as_ref().and_then(|s| serde_json::to_value(s).ok());
        self.page.selection = selection;
        self.stores.prefs.update(cx, |store, cx| {
            store.update(
                |prefs| match value {
                    Some(value) => {
                        prefs.client.insert(key, value);
                    }
                    None => {
                        prefs.client.remove(&key);
                    }
                },
                cx,
            )
        });
        cx.notify();
    }

    fn set_selected_keys(&mut self, keys: Vec<String>, opted_out: bool, cx: &mut Context<Self>) {
        let known_keys = self.candidates().iter().map(|c| c.key.clone()).collect();
        self.set_selection(
            Some(Selection {
                known_keys,
                keys,
                opted_out,
            }),
            cx,
        );
    }

    fn toggle_keys(&mut self, keys: &[String], checked: bool, cx: &mut Context<Self>) {
        let mut next: Vec<String> = self.selected(cx).into_iter().map(|c| c.key).collect();
        for key in keys {
            next.retain(|k| k != key);
            if checked {
                next.push(key.clone());
            }
        }
        self.set_selected_keys(next, false, cx);
    }

    fn imported_total(&self) -> usize {
        let run = &self.page.run;
        run.last_selection
            .iter()
            .map(|key| run.imported_threads.get(key).copied().unwrap_or(0))
            .sum()
    }

    /// Start: import the picked projects first, else finish now.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.page.importing {
            return;
        }
        self.page.keep_choices = self.page.scan_requested && self.page.scan.data.is_none();
        let selected = self.selected(cx);
        if selected.is_empty() {
            self.finish_after_import(cx);
            return;
        }
        // Stored now, so after a restart mid-import these stay checked even once they exist.
        self.set_selected_keys(selected.iter().map(|c| c.key.clone()).collect(), false, cx);
        self.run_import(selected, cx);
    }

    /// `runImport`: creates the projects that do not exist yet, then imports each one's history.
    fn run_import(&mut self, selection: Vec<Candidate>, cx: &mut Context<Self>) {
        self.page.importing = true;
        self.page.run.warning.clear();
        self.page.run.last_selection = selection.iter().map(|c| c.key.clone()).collect();
        self.stores.nav.update(cx, |nav, _| nav.hold = true);
        let generation = self.page.generation;
        let stores = self.stores.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let alive = |this: &WeakEntity<Self>, cx: &mut AsyncApp| {
                this.read_with(cx, |this, _| this.page.generation == generation)
                    .unwrap_or(false)
            };
            let mut imported_count = 0usize;
            let mut skipped = 0usize;
            let mut refresh = false;
            let Ok(done) = this.read_with(cx, |this, _| {
                selection
                    .iter()
                    .filter(|c| this.page.run.imported_projects.contains_key(&c.key))
                    .count()
            }) else {
                return;
            };
            imported_count += done;
            for candidate in &selection {
                if !alive(&this, cx) {
                    return;
                }
                let known = this
                    .read_with(cx, |this, cx| {
                        if this.page.run.imported_projects.contains_key(&candidate.key) {
                            return None;
                        }
                        Some(model::resolve_project_id(&this.stores.shell.read(cx).shell.projects, candidate))
                    })
                    .ok()
                    .flatten();
                let Some(known) = known else { continue };
                let project_id = match known {
                    Some(id) => id,
                    None => {
                        let (project_id, command_id) = this
                            .update(cx, |this, _| {
                                this.page
                                    .run
                                    .attempts
                                    .entry(candidate.key.clone())
                                    .or_insert_with(|| {
                                        let id = crate::client::new_id();
                                        let command = format!("onboarding:project:create:{id}");
                                        (id, command)
                                    })
                                    .clone()
                            })
                            .unwrap_or_default();
                        let reply = stores.client.call_with_reply(
                            "projects.mutate",
                            json!({
                                "type": "project.create",
                                "commandId": command_id,
                                "projectId": project_id,
                                "title": candidate.title,
                                "workspaceRoot": candidate.path,
                                "createWorkspaceRootIfMissing": false,
                                "defaultModelSelection": null,
                            }),
                        );
                        let result = reply.recv().await;
                        if !alive(&this, cx) {
                            return;
                        }
                        match result {
                            Ok(Ok(_)) => project_id,
                            Ok(Err(_)) => {
                                let _ = this.update(cx, |this, _| this.page.run.attempts.remove(&candidate.key));
                                refresh = true;
                                continue;
                            }
                            Err(_) => continue,
                        }
                    }
                };
                let reply = stores.client.call_with_reply(
                    "agentSessions.import",
                    json!({"projectId": project_id, "expectedWorkspaceRoot": candidate.path}),
                );
                let result = reply.recv().await;
                if !alive(&this, cx) {
                    return;
                }
                match result {
                    Ok(Ok(value)) => {
                        let count = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
                        let (imported, skipped_here) = (count("importedCount"), count("skippedCount"));
                        skipped += skipped_here;
                        let _ = this.update(cx, |this, _| {
                            let run = &mut this.page.run;
                            *run.imported_threads.entry(candidate.key.clone()).or_default() += imported;
                            if imported > 0 {
                                run.with_history.insert(candidate.key.clone(), project_id.clone());
                            }
                            if skipped_here == 0 {
                                run.imported_projects.insert(candidate.key.clone(), project_id.clone());
                            }
                        });
                        if skipped_here == 0 {
                            imported_count += 1;
                        }
                    }
                    Ok(Err(_)) => {
                        let _ = this.update(cx, |this, _| this.page.run.attempts.remove(&candidate.key));
                        refresh = true;
                    }
                    Err(_) => {}
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.stores.nav.update(cx, |nav, _| nav.hold = false);
                if this.page.generation != generation {
                    return;
                }
                if refresh {
                    this.refresh_scan(cx);
                }
                this.page.importing = false;
                if imported_count < selection.len() {
                    this.page.run.warning = model::import_warning(this.imported_total(), skipped);
                }
                this.finish_after_import(cx);
            });
        })
        .detach();
    }

    /// `finishAfterImport`: lands in the first project that brought history, once it exists.
    fn finish_after_import(&mut self, cx: &mut Context<Self>) {
        let run = &self.page.run;
        let landing = model::landing_project(&run.last_selection, &run.with_history, &run.imported_projects);
        // Busy until setup is saved, so Start cannot run the import again meanwhile.
        self.page.importing = true;
        cx.notify();
        let Some(project_id) = landing else {
            self.finish(None, cx);
            return;
        };
        self.stores.nav.update(cx, |nav, _| nav.hold = true);
        let generation = self.page.generation;
        let arrived = self.wait_for_project(project_id.clone(), cx);
        cx.spawn(async move |this, cx| {
            let arrived = arrived.recv().await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.stores.nav.update(cx, |nav, _| nav.hold = false);
                if this.page.generation == generation {
                    this.finish(arrived.then_some(project_id), cx);
                }
            });
        })
        .detach();
    }

    fn wait_for_project(&mut self, project_id: String, cx: &mut Context<Self>) -> async_channel::Receiver<bool> {
        let (sender, receiver) = async_channel::bounded(1);
        if self.stores.shell.read(cx).shell.project(&project_id).is_some() {
            let _ = sender.try_send(true);
            return receiver;
        }
        let timeout = sender.clone();
        self.waiting = Some((project_id, sender));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PROJECT_TIMEOUT).await;
            let _ = timeout.try_send(false);
            let _ = this.update(cx, |this, _| this.waiting = None);
        })
        .detach();
        receiver
    }

    fn project_arrived(&mut self, cx: &mut Context<Self>) {
        let arrived = self
            .waiting
            .as_ref()
            .is_some_and(|(id, _)| self.stores.shell.read(cx).shell.project(id).is_some());
        if arrived && let Some((_, sender)) = self.waiting.take() {
            let _ = sender.try_send(true);
        }
    }

    /// `finish`: saves setup as done, then leaves for the landing project or home.
    fn finish(&mut self, project_id: Option<String>, cx: &mut Context<Self>) {
        if self.page.finishing {
            return;
        }
        self.page.finishing = true;
        complete_onboarding(&self.stores, cx);
        let (warning, imported) = (self.page.run.warning.clone(), self.imported_total());
        let keep = self.page.keep_choices;
        self.stores.nav.update(cx, |nav, _| nav.hold = false);
        if !keep {
            self.set_selection(None, cx);
        }
        // `openNewThread(projectRef, { replace: true })`, else home.
        self.stores.replace(Route::Draft { project_id }, cx);
        if !warning.is_empty() {
            let toast = Toast::warning(t("Some history was not imported")).description(warning).sticky();
            self.stores.show_toast(toast, cx);
        } else if imported > 0 {
            let title = t_with(
                "{count, plural, one {Imported {count} thread} other {Imported {count} threads}}",
                &[("count", &crate::i18n::number(imported))],
            );
            self.stores.show_toast(Toast::success(title), cx);
        }
        self.page.finishing = false;
    }
}

// Rendering.

/// `RowIcon`: rows share one icon column, so names, checkboxes and steps line up down the page.
fn row_icon(child: impl IntoElement, cx: &App) -> Div {
    div()
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .child(child)
}

/// `Button` at `size="xs"`: 24px tall, 12px text, a 14px icon.
fn button_xs(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    dialog::button_with(id, None, "", variant, enabled, cx)
        .h(px(24.))
        .px(px(7.))
        .gap(px(6.))
        .tw_xs()
        .children(icon.map(|icon| lucide(icon).size(px(14.)).mx(px(-2.)).text_color(muted)))
        .child(tracked(label, 0.))
}

/// `Button` at `size="sm"`: 28px tall.
fn button_sm(id: impl Into<ElementId>, label: impl Into<SharedString>, variant: Variant, enabled: bool, cx: &App) -> Stateful<Div> {
    dialog::button_with(id, None, "", variant, enabled, cx)
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
        .child(tracked(label, 0.))
}

/// `ui/checkbox.tsx` at `sm:size-4`.
fn checkbox(checked: bool, indeterminate: bool, enabled: bool, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let on = checked && !indeterminate;
    let rest = if theme.is_dark() {
        theme.background.blend(theme.input.opacity(0.32))
    } else {
        theme.background
    };
    let indicator = |fill: Option<Hsla>, glyph: AnyElement| {
        div()
            .absolute()
            .top(px(-1.))
            .left(px(-1.))
            .right(px(-1.))
            .bottom(px(-1.))
            .rounded(px(4.))
            .when_some(fill, |d, fill| d.bg(fill))
            .flex()
            .items_center()
            .justify_center()
            .child(glyph)
    };
    div()
        .relative()
        .size(px(16.))
        .flex_none()
        .rounded(px(4.))
        .border_1()
        // GPUI strokes the border over the indicator that covers it in CSS.
        .border_color(if on { theme.primary } else { theme.input })
        .bg(rest)
        .when(!on && !indeterminate, |d| d.shadow(dialog::control_shadow()))
        .when(on, |d| {
            d.child(indicator(Some(theme.primary), checkbox_glyph(false, theme.primary_foreground, window)))
        })
        .when(indeterminate, |d| d.child(indicator(None, checkbox_glyph(true, theme.foreground, window))))
        .when(!enabled, |d| d.opacity(0.64))
}

/// `WelcomeSection`: one band, its label on the left and its rows on the right.
fn section(title: String, wide: bool, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let label = div()
        .w(px(96.))
        .flex_none()
        .tw(14., 40.)
        .text_color(theme.muted_foreground)
        .child(title);
    let body = v_flex().flex_1().min_w_0().children(rows);
    let band = if wide {
        h_flex().items_start().gap(px(40.)).child(label).child(body)
    } else {
        v_flex().child(label).child(body)
    };
    band.py_4()
        .border_b_1()
        .border_color(theme.border.opacity(0.6))
        .into_any_element()
}

impl WelcomeView {
    /// `AgentRow`.
    fn agent_row(
        &self,
        provider: &Provider,
        state: AgentState,
        compact: bool,
        action: Option<AnyElement>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let name = model::agent_name(provider);
        let detail = model::agent_detail(provider, state, compact);
        let extra = crate::theme::extra(cx);
        let status: Option<AnyElement> = match state {
            AgentState::Ready => Some(
                h_flex()
                    .relative()
                    .top(px(-1.))
                    .gap(px(6.))
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(extra.success_foreground)
                    .child(lucide(Lucide::Check).size(px(14.)).text_color(extra.success_foreground))
                    .child(crate::i18n::t_jsx_ctx("Ready", "agent status"))
                    .into_any_element(),
            ),
            AgentState::Checking => Some(
                div()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t_jsx("Checking…"))
                    .into_any_element(),
            ),
            // The action sits in a block, a pixel under the row's middle.
            _ => action.map(|a| div().relative().top(px(1.)).child(a).into_any_element()),
        };
        h_flex()
            .gap_3()
            .map(|d| if compact { d.min_h(px(36.)) } else { d.min_h(px(40.)).py_1() })
            .child(row_icon(
                agent_icon(&provider.driver, &name, if compact { 16. } else { 18. }, false, window, cx),
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .tw_sm()
                            .text_color(theme.foreground)
                            .when(!compact, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(name),
                    )
                    .children(detail.map(|detail| {
                        div()
                            .line_clamp(2)
                            .tw(12., 19.5)
                            .text_color(theme.muted_foreground)
                            .child(detail)
                    })),
            )
            .children(status.map(|s| div().flex_none().child(s)))
            .into_any_element()
    }

    /// `actionFor`: one action per agent, the same in the list and in the grid.
    fn action_for(&self, provider: &Provider, state: AgentState, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.settings(cx);
        let config_loaded = !settings.is_null();
        let id = SharedString::from(format!("welcome-action-{}", provider.instance_id));
        let settings_action = |label: String, cx: &mut Context<Self>| {
            button_xs(id.clone(), None, label, Variant::Outline, true, cx)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::OpenSettings(Pane::Providers))))
                .into_any_element()
        };
        if state == AgentState::Disabled {
            let provider = provider.clone();
            return button_xs(id, None, t_jsx("Turn on"), Variant::Outline, config_loaded, cx)
                .when(config_loaded, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| this.turn_on(&provider, cx)))
                })
                .into_any_element();
        }
        // Settings updates a broken CLI the way it was installed, including a custom path.
        if model::is_broken_version(provider) {
            return settings_action(t_ctx("Update", "verb, updates an agent CLI"), cx);
        }
        if config_loaded && model::codex_needs_setup(provider, &settings) {
            let instance_id = provider.instance_id.clone();
            return button_xs(id, None, t_jsx("Set up"), Variant::Outline, true, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let open = this.page.codex_setup.as_deref() == Some(instance_id.as_str());
                    this.page.codex_setup = (!open).then(|| instance_id.clone());
                    cx.notify();
                }))
                .into_any_element();
        }
        if model::is_installable(&provider.driver)
            && !model::is_broken_version(provider)
            && matches!(state, AgentState::Install | AgentState::SignIn)
        {
            let label = if state == AgentState::SignIn { t("Sign in") } else { t("Install") };
            let open = self
                .page
                .terminal
                .as_ref()
                .is_some_and(|t| t.instance_id == provider.instance_id);
            let enabled = config_loaded && !open;
            let provider = provider.clone();
            return button_xs(id, Some(Lucide::Terminal), label, Variant::Outline, enabled, cx)
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |this, _, window, cx| this.open_terminal(&provider, window, cx)))
                })
                .into_any_element();
        }
        settings_action(
            match state {
                AgentState::SignIn => t("Sign in"),
                AgentState::Attention => t("Details"),
                _ => t("Set up"),
            },
            cx,
        )
    }

    fn render_agents(&mut self, label: &str, wide: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let agents = self.agents(cx);
        let settings = self.settings(cx);
        // Opened once the finished checks find nothing, since adding an agent is then the
        // task; a later check never closes it.
        if self.page.more_open.is_none() && !agents.checking && agents.found.is_empty() {
            self.page.more_open = Some(true);
        }
        let show_more = self.page.more_open.unwrap_or(false);
        let acp_allowed = model::driver_allowed(&self.stores.config.read(cx).config.raw, "acpRegistry");
        let mut rows: Vec<AnyElement> = Vec::new();
        for provider in &agents.found {
            let state = model::agent_state(provider, &settings);
            let action = self.action_for(provider, state, cx);
            rows.push(self.agent_row(provider, state, false, Some(action), window, cx));
        }
        if agents.checking && agents.found.is_empty() {
            rows.push(
                div()
                    .tw(14., 40.)
                    .text_color(theme.muted_foreground)
                    .child(t_text("Checking {1}…", &[label], None))
                    .into_any_element(),
            );
        }
        let found_any = !agents.found.is_empty();
        let foreground = theme.foreground;
        let stack = (!show_more && (!agents.available.is_empty() || acp_allowed)).then(|| {
            h_flex()
                .gap_2()
                .children(agents.available.iter().take(6).map(|p| {
                    agent_icon(&p.driver, &model::agent_name(p), 14., true, window, cx)
                }))
                .when(acp_allowed, |d| d.child(agent_icon("acpRegistry", "ACP Registry", 14., true, window, cx)))
        });
        rows.push(
            h_flex()
                .id("welcome-more-agents")
                .group("welcome-more-agents")
                .min_h(px(40.))
                .w_full()
                .gap_3()
                .rounded(px(6.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.page.more_open = Some(!show_more);
                    cx.notify();
                }))
                .child(row_icon(lucide(Lucide::Plus).size(px(16.)).text_color(theme.muted_foreground), cx))
                .child(
                    div()
                        .id("welcome-more-agents-label")
                        .tw_sm()
                        .text_color(if found_any { theme.muted_foreground } else { foreground })
                        .group_hover("welcome-more-agents", move |s| s.text_color(foreground))
                        .child(if found_any { t("Add more agents") } else { t("Set up an agent") }),
                )
                .children(stack)
                .child(
                    lucide(if show_more { Lucide::ChevronUp } else { Lucide::ChevronDown })
                        .size(px(16.))
                        .ml_auto()
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
                .into_any_element(),
        );
        if show_more {
            let mut grid = Vec::new();
            for pair in agents.available.chunks(2) {
                let mut cells = Vec::new();
                for provider in pair {
                    let state = model::agent_state(provider, &settings);
                    let action = self.action_for(provider, state, cx);
                    cells.push(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.agent_row(provider, state, true, Some(action), window, cx))
                            .into_any_element(),
                    );
                }
                if wide && cells.len() == 1 {
                    cells.push(div().flex_1().min_w_0().into_any_element());
                }
                grid.push(if wide {
                    h_flex().gap(px(32.)).children(cells).into_any_element()
                } else {
                    v_flex().children(cells).into_any_element()
                });
            }
            rows.extend(grid);
            if acp_allowed {
                rows.push(
                    h_flex()
                        .min_h(px(36.))
                        .gap_3()
                        .child(row_icon(agent_icon("acpRegistry", "ACP Registry", 16., false, window, cx), cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .tw_sm()
                                .text_color(theme.muted_foreground)
                                .child(t_jsx("More agents in the ACP Registry")),
                        )
                        .child(
                            button_xs("welcome-acp-browse", None, t_jsx("Browse"), Variant::Outline, true, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.open_add_provider(window, cx))),
                        )
                        .into_any_element(),
                );
            }
        }
        if let Some(codex) = self.codex_card(cx) {
            let card = match self.managed_codex_card(&codex, cx) {
                Some(card) => card,
                None => self.render_codex_card(&codex, window, cx),
            };
            rows.push(div().mt_2().child(card).into_any_element());
        }
        if self.page.terminal.is_some() {
            rows.push(self.render_terminal(cx));
        }
        section(t("Agents"), wide, rows, cx)
    }

    /// The managed Codex setup (`ManagedCodexSetup presentation="onboarding"`), once Codex uses
    /// ChatGPT's runtime; `None` while it uses the CLI.
    fn managed_codex_card(&mut self, provider: &Provider, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::ui::settings::providers::codex::{CodexSetup, CodexSetupOptions, ModeChange, Presentation};
        let settings = self.settings(cx);
        let instance = settings.pointer("/providerInstances").and_then(|m| m.get(&provider.instance_id));
        if crate::ui::settings::providers::codex::setup_mode(instance.and_then(|i| i.get("config"))) != "managed" {
            self.page.codex_managed = self
                .page
                .codex_managed
                .take()
                .filter(|setup| setup.read(cx).auto_starting());
            return None;
        }
        let setup = match self.page.codex_managed.clone().filter(|s| s.read(cx).instance_id == provider.instance_id) {
            Some(setup) => setup,
            None => {
                let view = cx.entity().downgrade();
                let mode_provider = provider.clone();
                let on_mode_change: ModeChange = Rc::new(move |mode, window, cx| {
                    let _ = view.update(cx, |this, cx| this.change_codex_mode(&mode_provider, mode == "managed", window, cx));
                });
                let id = provider.instance_id.clone();
                let setup = cx.new(|cx| {
                    CodexSetup::new(
                        id,
                        CodexSetupOptions {
                            presentation: Presentation::Onboarding,
                            section: true,
                            allow_existing_cli: true,
                            auto_start: false,
                            on_mode_change: Some(on_mode_change),
                            on_sign_in_cancelled: None,
                        },
                        cx,
                    )
                });
                self.page.codex_managed = Some(setup.clone());
                setup
            }
        };
        let name = model::agent_name(provider);
        setup.update(cx, |setup, _| setup.display_name = Some(name));
        Some(setup.into_any_element())
    }

    /// "Continue with ChatGPT" on the CLI card: switch Codex to ChatGPT's runtime, and have its
    /// managed setup start on its own once it shows (`requested`).
    fn continue_with_chatgpt(&mut self, provider: &Provider, window: &mut Window, cx: &mut Context<Self>) {
        use crate::ui::settings::providers::codex::{CodexSetup, CodexSetupOptions, ModeChange, Presentation};
        let view = cx.entity().downgrade();
        let mode_provider = provider.clone();
        let on_mode_change: ModeChange = Rc::new(move |mode, window, cx| {
            let _ = view.update(cx, |this, cx| this.change_codex_mode(&mode_provider, mode == "managed", window, cx));
        });
        let id = provider.instance_id.clone();
        let setup = cx.new(|cx| {
            CodexSetup::new(
                id,
                CodexSetupOptions {
                    presentation: Presentation::Onboarding,
                    section: true,
                    allow_existing_cli: true,
                    auto_start: true,
                    on_mode_change: Some(on_mode_change),
                    on_sign_in_cancelled: None,
                },
                cx,
            )
        });
        self.page.codex_managed = Some(setup);
        self.change_codex_mode(provider, true, window, cx);
    }

    /// `CodexSetupSection presentation="onboarding"` as a `CodexWelcomeCard`.
    fn render_codex_card(&self, provider: &Provider, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let settings = self.settings(cx);
        let managed = settings
            .pointer("/providerInstances")
            .and_then(|m| m.get(&provider.instance_id))
            .and_then(|i| i.pointer("/config/setupMode"))
            .and_then(Value::as_str)
            == Some("managed");
        let state = model::onboarding_state(provider);
        let ready = provider.enabled && state == AgentState::Ready;
        let checking = state == AgentState::Checking;
        let authenticated = provider.raw.pointer("/auth/status").and_then(Value::as_str) == Some("authenticated");
        let headline = model::summary_headline(provider);
        let email = provider
            .raw
            .pointer("/auth/email")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|e| !e.is_empty());
        let description = if managed {
            t("Code with your ChatGPT subscription.")
        } else if ready {
            email.map_or_else(|| t("Connected with your Codex CLI."), signed_in_as)
        } else if checking {
            t("Checking your Codex CLI...")
        } else if provider.installed {
            headline.clone()
        } else {
            t("Code with your ChatGPT subscription.")
        };
        let chatgpt_provider = provider.clone();
        let chatgpt = dialog::button_with("welcome-codex-chatgpt", None, "", Variant::Primary, true, cx)
            .h(px(28.))
            .px(px(9.))
            .gap(px(6.))
            .child(agent_icon_fill("codex", theme.primary_foreground, 16., window, cx))
            .child(tracked(t_jsx("Continue with ChatGPT"), 0.))
            .on_click(cx.listener(move |this, _, window, cx| this.continue_with_chatgpt(&chatgpt_provider, window, cx)))
            .into_any_element();
        let control: Option<AnyElement> = if managed {
            Some(chatgpt)
        } else if ready {
            Some(
                h_flex()
                    .gap(px(6.))
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(extra.success_foreground)
                    .child(lucide(Lucide::Check).size(px(14.)).text_color(extra.success_foreground))
                    .child(t_jsx("Ready"))
                    .into_any_element(),
            )
        } else if checking {
            Some(div().tw_xs().text_color(theme.muted_foreground).child(t_jsx("Checking...")).into_any_element())
        } else if authenticated {
            Some(div().tw_xs().text_color(theme.muted_foreground).child(headline).into_any_element())
        } else {
            Some(chatgpt)
        };
        let secondary = (managed || (!authenticated && !ready && !checking)).then(|| {
            let provider = provider.clone();
            button_sm("welcome-codex-cli", t_jsx("Use existing CLI"), Variant::GhostMuted, true, cx)
                .on_click(cx.listener(move |this, _, window, cx| this.change_codex_mode(&provider, false, window, cx)))
                .into_any_element()
        });
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .px_4()
            .py_4()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(agent_icon_fill("codex", theme.foreground, 20., window, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(model::agent_name(provider)),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .tw(12., 19.5)
                                    .text_color(theme.muted_foreground)
                                    .child(description),
                            ),
                    )
                    .child(h_flex().flex_none().flex_wrap().justify_end().gap_2().children(secondary).children(control)),
            )
            .into_any_element()
    }

    /// `AgentInstallTerminal`: the command typed into a shell for the user to review and run.
    fn render_terminal(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(terminal) = self.page.terminal.as_ref() else {
            return div().into_any_element();
        };
        let muted = theme.muted_foreground;
        let message: AnyElement = match terminal.step {
            TerminalStep::WriteFailed => {
                let (text, ranges) =
                    crate::ui::pages::rich_ranges("Run <code>{2}</code> in this terminal.", &["", &terminal.command]);
                StyledText::new(text)
                    .with_highlights(ranges.into_iter().map(|range| {
                        (
                            range,
                            HighlightStyle {
                                background_color: Some(theme.muted),
                                ..Default::default()
                            },
                        )
                    }))
                    .into_any_element()
            }
            TerminalStep::Ready => t("Review the command, then press Enter to run it.").into_any_element(),
            TerminalStep::OpenFailed => t("Could not open the setup terminal.").into_any_element(),
            TerminalStep::Preparing => t("Preparing command...").into_any_element(),
        };
        let shown = matches!(terminal.step, TerminalStep::Ready | TerminalStep::WriteFailed);
        v_flex()
            .mt_4()
            .overflow_hidden()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.border.opacity(0.6))
                    .bg(theme.background)
                    .px_3()
                    .py(px(6.))
                    .child(
                        div()
                            .tw_2xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child(message),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .when(terminal.step == TerminalStep::OpenFailed, |d| {
                                d.child(
                                    button_xs("welcome-terminal-retry", None, t_jsx("Retry"), Variant::Ghost, true, cx)
                                        .on_click(cx.listener(|this, _, window, cx| this.start_terminal(window, cx))),
                                )
                            })
                            .child(
                                button_xs("welcome-terminal-close", None, t_jsx("Close"), Variant::GhostMuted, true, cx)
                                    .on_click(cx.listener(|this, _, _, cx| this.close_terminal(true, cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .h(px(256.))
                    .when_some(terminal.view.clone().filter(|_| shown), |d, view| d.child(view)),
            )
            .into_any_element()
    }

    /// `FindProjectsSection`: asks before reading agent history.
    fn render_find(&mut self, sources: &str, wide: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let disabled = self.page.importing;
        let include = self.page.include_usage;
        let rows = vec![
            h_flex()
                .min_h(px(40.))
                .py_1()
                .gap_3()
                .child(row_icon(lucide(Lucide::FolderSearch).size(px(16.)).text_color(theme.muted_foreground), cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(t_jsx("Bring in your projects")),
                        )
                        .child(div().tw_xs().text_color(theme.muted_foreground).child(t_text(
                            "T3 Code can read your {1} session history to find the folders you worked in, and their git remotes.",
                            &[sources],
                            None,
                        ))),
                )
                .child(
                    button_sm("welcome-find-projects", t_jsx("Find my projects"), Variant::Outline, !disabled, cx)
                        .when(!disabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.find_projects(cx)))),
                )
                .into_any_element(),
            h_flex()
                .id("welcome-usage-access")
                .gap_3()
                .py_1()
                .pl_8()
                .tw_xs()
                .when(!disabled, |d| {
                    d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                        this.page.include_usage = !this.page.include_usage;
                        cx.notify();
                    }))
                })
                .child(row_icon(checkbox(include, false, !disabled, window, cx), cx))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Also show my usage stats from these agents, which can read their sign-in to check limits")),
                )
                .into_any_element(),
        ];
        section(t("Projects"), wide, rows, cx)
    }

    /// `ImportRowMeta`: which agents saw the project, its thread count, and when.
    fn row_meta(&self, sources: Option<&[String]>, threads: u64, last: Option<&str>, window: &Window, cx: &App) -> Div {
        let theme = cx.theme();
        let now = chrono::Utc::now().timestamp_millis();
        h_flex()
            .ml_auto()
            .flex_none()
            .gap_1()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .children(model::IMPORT_SOURCES.iter().map(|source| {
                div()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(sources.is_some_and(|s| s.iter().any(|x| x == source)), |d| {
                        d.child(agent_icon(source, model::import_source_name(source), 12., false, window, cx))
                    })
            }))
            .child(div().w(px(40.)).text_right().child(threads.to_string()))
            .child(div().w(px(36.)).text_right().whitespace_nowrap().child(model::age(last, now)))
    }

    /// `ImportCandidateRow`.
    fn candidate_row(
        &self,
        candidate: &Candidate,
        label: Option<&str>,
        nested: bool,
        checked: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let hover = theme.muted.opacity(0.4);
        let (name, parent) = model::split_path(&candidate.path);
        let key = candidate.key.clone();
        let enabled = !self.page.importing;
        let path = h_flex()
            .min_w_0()
            .items_baseline()
            .font_family(theme.mono_font_family.clone())
            .map(|d| {
                if label.is_some() {
                    d.tw_2xs().text_color(theme.muted_foreground)
                } else {
                    d.tw_xs()
                }
            })
            .when(!parent.is_empty(), |d| d.child(div().min_w_0().truncate().child(parent)))
            .child(div().flex_none().max_w_full().truncate().child(name));
        h_flex()
            .id(SharedString::from(format!("welcome-candidate-{}", candidate.key)))
            .gap(px(10.))
            .px_2()
            .py(px(6.))
            .rounded(px(6.))
            .when(nested, |d| d.pl_8())
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_keys(std::slice::from_ref(&key), !checked, cx)))
            })
            .child(checkbox(checked, false, enabled, window, cx))
            .child(
                h_flex()
                    .id(SharedString::from(format!("welcome-candidate-path-{}", candidate.key)))
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap_2()
                    .overflow_hidden()
                    .tooltip(tip(candidate.path.clone()))
                    .children(label.map(|label| {
                        div()
                            .min_w_0()
                            .truncate()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(label.to_owned())
                    }))
                    .child(path),
            )
            .child(self.row_meta(
                (!nested).then_some(candidate.sources.as_slice()),
                candidate.thread_count,
                candidate.last_active_at.as_deref(),
                window,
                cx,
            ))
            .into_any_element()
    }

    /// A collapsible group header: its checkbox picks every member, the rest folds it.
    #[allow(clippy::too_many_arguments)]
    fn group_header(
        &self,
        id: String,
        keys: Vec<String>,
        selected: usize,
        open: bool,
        title: AnyElement,
        meta: AnyElement,
        on_toggle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let hover = theme.muted.opacity(0.4);
        let enabled = !self.page.importing;
        let all = selected == keys.len();
        h_flex()
            .id(SharedString::from(format!("welcome-group-{id}")))
            .gap(px(10.))
            .px_2()
            .py(px(6.))
            .rounded(px(6.))
            .hover(move |s| s.bg(hover))
            .child(
                div()
                    .id(SharedString::from(format!("welcome-group-check-{id}")))
                    .when(enabled, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_keys(&keys, !all, cx);
                        }))
                    })
                    .child(checkbox(all, selected > 0 && !all, enabled, window, cx)),
            )
            .child(
                h_flex()
                    .id(SharedString::from(format!("welcome-group-trigger-{id}")))
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_toggle(this, cx);
                        cx.notify();
                    }))
                    .child(
                        lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight })
                            .size(px(14.))
                            .flex_none()
                            .text_color(theme.muted_foreground),
                    )
                    .child(title)
                    .child(meta),
            )
            .into_any_element()
    }

    /// `ImportCandidateList`: repositories, then the other folders folded away.
    fn candidate_list(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let selected: HashSet<String> = self.selected(cx).into_iter().map(|c| c.key).collect();
        let (repositories, other) = model::group_projects(self.candidates());
        let mut rows = Vec::new();
        for group in &repositories {
            if let [only] = group.candidates.as_slice() {
                rows.push(self.candidate_row(only, Some(&group.label), false, selected.contains(&only.key), window, cx));
                continue;
            }
            let keys: Vec<String> = group.candidates.iter().map(|c| c.key.clone()).collect();
            let count = keys.iter().filter(|k| selected.contains(*k)).count();
            let open = !self.page.closed_groups.contains(&group.key);
            let mut sources: Vec<String> = Vec::new();
            for c in &group.candidates {
                for s in &c.sources {
                    if !sources.contains(s) {
                        sources.push(s.clone());
                    }
                }
            }
            let group_key = group.key.clone();
            rows.push(self.group_header(
                group.key.clone(),
                keys,
                count,
                open,
                div()
                    .min_w_0()
                    .truncate()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(group.label.clone())
                    .into_any_element(),
                self.row_meta(Some(&sources), group.thread_count, group.last_active_at.as_deref(), window, cx)
                    .into_any_element(),
                move |this, _| {
                    if !this.page.closed_groups.remove(&group_key) {
                        this.page.closed_groups.insert(group_key.clone());
                    }
                },
                window,
                cx,
            ));
            if open {
                for c in &group.candidates {
                    rows.push(self.candidate_row(c, None, true, selected.contains(&c.key), window, cx));
                }
            }
        }
        if !other.is_empty() {
            let keys: Vec<String> = other.iter().map(|c| c.key.clone()).collect();
            let count = keys.iter().filter(|k| selected.contains(*k)).count();
            let open = self.page.other_open;
            rows.push(self.group_header(
                "other".into(),
                keys,
                count,
                open,
                div()
                    .min_w_0()
                    .truncate()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(t_jsx("Other folders"))
                    .into_any_element(),
                div()
                    .ml_auto()
                    .flex_none()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t_with(
                        "{count, plural, one {{count} folder} other {{count} folders}}",
                        &[("count", &crate::i18n::number(other.len()))],
                    ))
                    .into_any_element(),
                |this, _| this.page.other_open = !this.page.other_open,
                window,
                cx,
            ));
            if open {
                for c in &other {
                    rows.push(self.candidate_row(c, None, true, selected.contains(&c.key), window, cx));
                }
            }
        }
        rows
    }

    /// `ProjectsSection`: what the scan found, and which of it Start imports.
    fn render_projects(&mut self, sources: &str, wide: bool, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let candidates = self.candidates().to_vec();
        let scan = &self.page.scan;
        let retry = |cx: &mut Context<Self>| {
            button_sm("welcome-scan-retry", t_jsx("Retry"), Variant::Ghost, true, cx)
                .on_click(cx.listener(|this, _, _, cx| this.refresh_scan(cx)))
        };
        if scan.data.is_none() && scan.error.is_none() && !scan.pending {
            return None;
        }
        if scan.pending && candidates.is_empty() {
            let row = div()
                .tw(14., 40.)
                .text_color(muted)
                .child(t_text("Looking for projects in your {1} history…", &[sources], None))
                .into_any_element();
            return Some(section(t("Projects"), wide, vec![row], cx));
        }
        if let Some(error) = scan.error.clone().filter(|_| candidates.is_empty()) {
            let row = h_flex()
                .min_h(px(40.))
                .justify_between()
                .gap_3()
                .tw_sm()
                .text_color(muted)
                .child(div().child(t_with("Could not check projects. {error}", &[("error", &error)])))
                .child(retry(cx))
                .into_any_element();
            return Some(section(t("Projects"), wide, vec![row], cx));
        }
        let truncated = scan.data.as_ref().is_some_and(|d| d.truncated);
        if candidates.is_empty() {
            return truncated.then(|| {
                let row = div().tw(12., 40.).text_color(muted).child(scan_limit_message()).into_any_element();
                section(t("Projects"), wide, vec![row], cx)
            });
        }
        let scan_error = scan.error.clone();
        let selected = self.selected(cx);
        let selected_keys: HashSet<String> = selected.iter().map(|c| c.key.clone()).collect();
        let all_keys: Vec<String> = candidates.iter().map(|c| c.key.clone()).collect();
        // Checking the box picks recent new projects, else any new ones, else everything.
        let recent = self.recent(cx);
        let fresh: Vec<String> = candidates.iter().filter(|c| self.is_new(c, cx)).map(|c| c.key.clone()).collect();
        let defaults = if !recent.is_empty() {
            recent
        } else if !fresh.is_empty() {
            fresh
        } else {
            all_keys.clone()
        };
        let partial = !selected.is_empty()
            && selected.len() < candidates.len()
            && !(selected.len() == defaults.len() && defaults.iter().all(|k| selected_keys.contains(k)));
        let importing = self.page.importing;
        let any = !selected.is_empty();
        let reviewing = self.page.reviewing;
        let mut rows = vec![
            h_flex()
                .min_h(px(40.))
                .py_1()
                .gap_3()
                .child(
                    h_flex()
                        .id("welcome-import-all")
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .when(!importing, |d| {
                            d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                let keys = if any { Vec::new() } else { defaults.clone() };
                                this.set_selected_keys(keys, any, cx);
                            }))
                        })
                        .child(row_icon(checkbox(any, partial, !importing, window, cx), cx))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .tw_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child(if any {
                                            t_with(
                                                "{count, plural, one {Import {count} project and their threads} other {Import {count} projects and their threads}}",
                                                &[("count", &crate::i18n::number(selected.len()))],
                                            )
                                        } else {
                                            t("Import projects and their threads")
                                        }),
                                )
                                .child(div().tw_xs().text_color(muted).child(t_text("From your {1} history", &[sources], None))),
                        ),
                )
                .child(
                    dialog::button_with("welcome-review", None, "", Variant::GhostMuted, true, cx)
                        .h(px(24.))
                        .px(px(7.))
                        .gap(px(6.))
                        .tw_xs()
                        .child(if reviewing {
                            t("Hide")
                        } else {
                            t_with(
                                "{count, plural, one {Review all {count}} other {Review all {count}}}",
                                &[("count", &crate::i18n::number(candidates.len()))],
                            )
                        })
                        .child(
                            lucide(if reviewing { Lucide::ChevronUp } else { Lucide::ChevronDown })
                                .size(px(14.))
                                .mx(px(-2.))
                                .text_color(muted),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.page.reviewing = !this.page.reviewing;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        ];
        if reviewing {
            let count = selected.len();
            let total = candidates.len();
            let list = self.candidate_list(window, cx);
            rows.push(
                v_flex()
                    .mx(px(-6.))
                    .mt_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_3()
                            .px_2()
                            .tw_xs()
                            .text_color(muted)
                            .child(t_with(
                                "{selected, plural, one {{selected} of {total} selected} other {{selected} of {total} selected}}",
                                &[("selected", &crate::i18n::number(count)), ("total", &crate::i18n::number(total))],
                            ))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(
                                        button_xs("welcome-select-all", None, t_jsx("Select all"), Variant::Ghost, count < total && !importing, cx)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if count < total {
                                                    let keys = this.candidates().iter().map(|c| c.key.clone()).collect();
                                                    this.set_selected_keys(keys, false, cx);
                                                }
                                            })),
                                    )
                                    .child(
                                        button_xs("welcome-select-none", None, t_jsx("Select none"), Variant::Ghost, count > 0 && !importing, cx)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if count > 0 {
                                                    this.set_selected_keys(Vec::new(), false, cx);
                                                }
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .mt_1()
                            .child(
                                div()
                                    .id("welcome-review-list")
                                    .max_h(px(320.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.review_scroll)
                                    .child(v_flex().gap(px(2.)).pr_3().children(list)),
                            )
                            .child(crate::ui::widgets::scrollbar("welcome-review-scrollbar", &self.review_scroll, cx)),
                    )
                    .into_any_element(),
            );
        }
        if truncated {
            rows.push(div().pl_8().tw_xs().text_color(muted).child(scan_limit_message()).into_any_element());
        }
        if let Some(error) = scan_error {
            rows.push(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .pl_8()
                    .tw_sm()
                    .text_color(muted)
                    .child(div().child(t_with("Could not check projects again. {error}", &[("error", &error)])))
                    .child(retry(cx))
                    .into_any_element(),
            );
        }
        Some(section(t("Projects"), wide, rows, cx))
    }

    /// `TelemetryNotice`, with the policy's own sentence when it turned usage data off.
    fn render_telemetry(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let color = theme.muted_foreground.opacity(0.7);
        let organization = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/managedPolicy")
            .filter(|p| p.pointer("/limits/telemetry") == Some(&json!(false)))
            .map(|p| p.get("organization").and_then(Value::as_str).unwrap_or("Your organization").to_owned());
        let (text, ranges) = match organization {
            None => crate::ui::pages::rich_ranges(
                "T3 Code collects pseudonymous product usage data to improve the app. To opt out, see the <a>privacy policy</a>.",
                &[],
            ),
            Some(org) => {
                let lead = format!("{} ", t_with("{organization} turned off product usage data.", &[("organization", &org)]));
                let (rest, ranges) = crate::ui::pages::rich_ranges("See the <a>privacy policy</a>.", &[]);
                let shift = lead.len();
                (format!("{lead}{rest}"), ranges.into_iter().map(|r| r.start + shift..r.end + shift).collect())
            }
        };
        let styled = StyledText::new(text).with_highlights(ranges.iter().map(|range| {
            (
                range.clone(),
                HighlightStyle {
                    underline: Some(UnderlineStyle {
                        color: Some(color.opacity(0.4)),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..Default::default()
                },
            )
        }));
        div()
            .mt_auto()
            .pt(px(48.))
            .tw(11., 17.875)
            .text_color(color)
            .child(
                InteractiveText::new("welcome-telemetry", styled).on_click(ranges, |_, _, cx| {
                    cx.open_url(PRIVACY_POLICY_URL)
                }),
            )
            .into_any_element()
    }
}

impl Render for WelcomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let wide = f32::from(window.viewport_size().width) >= SM;
        let label = {
            let label = self.stores.config.read(cx).config.raw.pointer("/environment/label").and_then(Value::as_str);
            label.map(str::to_owned).unwrap_or_else(|| t("this computer"))
        };
        let agents = self.agents(cx);
        let agent_ready = agents.ready_count > 0;
        let (source_count, sources) = model::import_sources(&self.stores.config.read(cx).config.providers);
        let agents_section = self.render_agents(&label, wide, window, cx);
        let projects = if self.page.scan_requested {
            self.render_projects(&sources, wide, window, cx)
        } else if source_count > 0 {
            Some(self.render_find(&sources, wide, window, cx))
        } else {
            None
        };
        let selected = self.selected(cx);
        let new_count = selected.iter().filter(|c| self.is_new(c, cx)).count();
        let importing = self.page.importing;
        let start_label = if importing {
            if selected.is_empty() { t("Starting…") } else { t("Importing…") }
        } else if new_count > 0 {
            t_with(
                "{count, plural, one {Import {count} project and start} other {Import {count} projects and start}}",
                &[("count", &crate::i18n::number(new_count))],
            )
        } else if !selected.is_empty() {
            t("Import threads and start")
        } else {
            t_ctx("Start", "verb, finishes setup")
        };
        let can_start = agent_ready && !importing;
        let (setting_up_text, setting_up_ranges) = crate::ui::pages::rich_ranges("Setting up <span>{2}</span>.", &["", &label]);
        let setting_up = StyledText::new(setting_up_text).with_highlights(setting_up_ranges.into_iter().map(|range| {
            (
                range,
                HighlightStyle {
                    color: Some(theme.foreground),
                    ..Default::default()
                },
            )
        }));
        let footer = h_flex()
            .mt_6()
            .flex_wrap()
            .justify_between()
            .gap_3()
            .child(if agent_ready {
                div().into_any_element()
            } else {
                button_with_start("welcome-start-without", t_jsx("Start without an agent"), Variant::GhostMuted, !importing, cx)
                    .when(!importing, |b| b.on_click(cx.listener(|this, _, _, cx| this.start(cx))))
                    .into_any_element()
            })
            .child(
                h_flex()
                    .gap_3()
                    .when(!agent_ready, |d| {
                        d.child(div().tw_xs().text_color(theme.muted_foreground).child(t_jsx("Set up one agent to start.")))
                    })
                    .child(
                        button_with_start("welcome-start", start_label, Variant::Primary, can_start, cx)
                            .when(can_start, |b| b.on_click(cx.listener(|this, _, _, cx| this.start(cx)))),
                    ),
            );
        let column = v_flex()
            .mx_auto()
            .w_full()
            .max_w(px(COLUMN_MAX))
            .min_h_full()
            .px_6()
            .pt(px(if wide { 80. } else { 48. }))
            .pb_8()
            .child(
                div()
                    .tw_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(tracked(t_jsx("Welcome to T3 Code"), TIGHT)),
            )
            .child(div().mt(px(6.)).tw_sm().text_color(theme.muted_foreground).child(setting_up))
            .child(
                v_flex()
                    .mt(px(40.))
                    .border_t_1()
                    .border_color(theme.border.opacity(0.6))
                    .child(agents_section)
                    .children(projects),
            )
            .child(footer)
            .child(self.render_telemetry(cx));
        v_flex()
            .id("welcome")
            .key_context("Welcome")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(theme.background)
            // The desktop window only moves where the page opts in, so keep a titlebar strip.
            .child(chrome::drag_area(div().id("welcome-titlebar")).w_full().h(px(chrome::top_bar())).flex_none())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("welcome-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            // `scrollbar-gutter: stable both-edges`.
                            .px(px(6.))
                            .child(column),
                    )
                    .child(crate::ui::widgets::scrollbar("welcome-scrollbar", &self.scroll, cx)),
            )
            .children(self.provider_dialogs.element())
    }
}

/// `Signed in as <RedactedSensitiveText/>.` with the account's email in its place.
fn signed_in_as(email: &str) -> String {
    t_parts("Signed in as <RedactedSensitiveText/>.")
        .into_iter()
        .map(|part| match part {
            crate::i18n::Rich::Text(text) => text,
            crate::i18n::Rich::Element { .. } => email.to_owned(),
            crate::i18n::Rich::Value(_) => String::new(),
        })
        .collect()
}

/// `Button` at its default size (32px). Labels keep Chromium's rounded text width.
fn button_with_start(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    dialog::button_with(id, None, "", variant, enabled, cx).child(tracked(label, 0.))
}

/// `FirstRunRecovery reason="connection"`: the workspace could not be confirmed in time.
pub fn recovery(view: &Entity<WelcomeView>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let view = view.downgrade();
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px_6()
        .bg(theme.background)
        .text_color(theme.foreground)
        .child(
            v_flex()
                .max_w(px(384.))
                .items_center()
                .text_center()
                .child(div().tw_lg().font_weight(FontWeight::SEMIBOLD).child(t("Still connecting")))
                .child(
                    div()
                        .mt_2()
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(t("T3 Code could not confirm this workspace.")),
                )
                .child(
                    dialog::button_with("first-run-reload", Some(Lucide::RefreshCw), t("Reload"), Variant::Outline, true, cx)
                        .mt_5()
                        .h(px(28.))
                        .px(px(9.))
                        .gap(px(6.))
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |view, cx| view.reload(cx));
                        }),
                ),
        )
        .into_any_element()
}
