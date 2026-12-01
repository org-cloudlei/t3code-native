//! ChatGPT-managed Codex: `CodexSetupSection.tsx` (`ManagedCodexSetup`, the onboarding
//! `CodexWelcomeCard`, `CodexManagedRuntimeFields`) with `CodexSetupSection.logic.ts`,
//! `ChatGptConnectionButton.tsx`, `ChatGptUsageButton.tsx`, `ChatGptAccountPicker.tsx`,
//! `AddCodexAccountDialog.tsx` (as `AddManagedCodexAccountDialog`) and `MultipleAccountsNote.tsx`.
//!
//! Sign-in uses the server's callback: this client talks to a loopback server, which receives
//! the provider's redirect itself, and there is no desktop bridge to catch it on the client.

use super::InstanceRow;
use super::auth::{Watch, failure_text, live_provider, live_input, redacted_email, watch};
use crate::i18n::t_jsx;
use super::jsx::rich_runs;
use crate::i18n::{Rich, t, t_ctx, t_parts, t_with};
use crate::model::str_field;
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::panes::sm_button;
use crate::ui::settings::{SettingsView, kit};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;

const CHATGPT_USAGE_URL: &str = "https://chatgpt.com/#settings/Usage";
const MULTIPLE_ACCOUNTS_FAQ_URL: &str = "https://github.com/pingdotgg/t3code/blob/main/docs/user/faq.md#can-i-add-a-bunch-of-accounts-for-one-provider";

/// `readCodexSetupMode`.
pub fn setup_mode(config: Option<&Value>) -> &'static str {
    if config.and_then(|c| c.get("setupMode")).and_then(Value::as_str) == Some("managed") {
        "managed"
    } else {
        "existing"
    }
}

fn running_install(phase: Option<&str>) -> bool {
    matches!(phase, Some("downloading" | "extracting" | "verifying"))
}

/// `settleProviderInstall`: whether the `started` install left a usable runtime, `None` until
/// it settles. Only a state of the same operation settles a running install.
pub fn settle_install(started: &Value, current: Option<&Value>) -> Option<bool> {
    let state = if running_install(str_field(started, "phase")) {
        let current = current?;
        (current.get("operationId") == started.get("operationId")).then_some(current)?
    } else {
        started
    };
    let phase = str_field(state, "phase");
    if running_install(phase) {
        return None;
    }
    Some(
        !matches!(phase, Some("failed" | "cancelled"))
            && state.get("installedVersion").is_some_and(|v| !v.is_null()),
    )
}

/// `settleAuthorizationPage`: the page once the flow waits on the browser, `Some(None)` once
/// it ends without one, `None` while it is still starting.
pub fn settle_page(state: Option<&Value>, flow_id: Option<&str>) -> Option<Option<String>> {
    let state = state?;
    let flow = str_field(state, "flowId")?;
    if flow_id.is_some_and(|f| f != flow) {
        return None;
    }
    match str_field(state, "phase") {
        Some("succeeded" | "failed" | "cancelled") => Some(None),
        Some("waiting") => {
            let interaction = state.get("interaction").filter(|i| i.is_object());
            let url = if interaction.and_then(|i| str_field(i, "type")) == Some("browser") {
                interaction.and_then(|i| str_field(i, "url"))
            } else {
                str_field(state, "authorizationUrl")
            };
            url.map(|url| Some(url.to_owned()))
        }
        _ => None,
    }
}

/// `usesChatGptSharing`.
fn uses_chatgpt_sharing(provider: Option<&Value>) -> bool {
    provider.is_some_and(|p| {
        p.pointer("/auth/status").and_then(Value::as_str) == Some("authenticated")
            && p.pointer("/auth/subscriptionSharing").and_then(Value::as_bool) == Some(true)
    })
}

/// `getOnboardingProviderState` is the Welcome page's; only its "checking" matters here.
fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_000_000.)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Presentation {
    Settings,
    Onboarding,
}

pub type ModeChange = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;
pub type Hook = Rc<dyn Fn(&mut Window, &mut App)>;

/// Settings' Codex views: each managed instance's setup, and Add ChatGPT account.
#[derive(Default)]
pub struct CodexState {
    setups: HashMap<String, Entity<CodexSetup>>,
    account: Option<(Entity<AddCodexAccountDialog>, Subscription)>,
}

impl CodexState {
    /// Drops the setups of instances no longer shown.
    pub fn retain_setup(&mut self, instance_id: &str) {
        self.setups.retain(|key, _| key == instance_id);
    }
}

/// `ChatGptConnectionButton`: the OpenAI mark and "Continue with ChatGPT" on a primary button.
pub fn chatgpt_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    small: bool,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let color = cx.theme().primary_foreground;
    dialog::button_with(id, None, "", Variant::Primary, enabled, cx)
        .when(small, |b| b.h(px(28.)).px(px(9.)).gap(px(6.)))
        .child(
            svg()
                .path("app-icons/OpenAI.svg")
                .size(px(16.))
                .flex_none()
                .mx(px(-2.))
                .text_color(color),
        )
        .child(crate::ui::tracked::tracked(label.into(), 0.))
}

/// `ManagedCodexSetup` (inside `CodexSetupSection` when `section`): installs the managed Codex
/// runtime, signs in with ChatGPT, and offers saved accounts to reconnect.
pub struct CodexSetup {
    pub instance_id: String,
    presentation: Presentation,
    /// `CodexSetupSection`'s wrapper: "Preparing sign-in." until the provider can sign in.
    section: bool,
    allow_existing_cli: bool,
    pub existing_cli_disabled: bool,
    pub display_name: Option<String>,
    auto_start: bool,
    auto_start_handled: bool,
    on_mode_change: Option<ModeChange>,
    on_sign_in_cancelled: Option<Hook>,
    stores: Stores,
    auth: Watch,
    install: Watch,
    picker_open: bool,
    picker_selection: Option<String>,
    requested_method: String,
    pending: bool,
    /// A sign-in this client started, until the provider reports the account.
    awaiting: bool,
    error: Option<String>,
    /// Bumped by Cancel or a new attempt, so the old attempt's follow-ups drop.
    operation: u64,
    pending_install: Option<(Value, u64, String)>,
    pending_page: Option<(String, u64)>,
    refreshed_flow: Option<String>,
    callback_help_open: bool,
    inputs: HashMap<String, Entity<InputState>>,
    callback_flow: String,
    revealed: bool,
    _subscriptions: Vec<Subscription>,
}

pub struct CodexSetupOptions {
    pub presentation: Presentation,
    pub section: bool,
    pub allow_existing_cli: bool,
    pub auto_start: bool,
    pub on_mode_change: Option<ModeChange>,
    pub on_sign_in_cancelled: Option<Hook>,
}

impl CodexSetup {
    pub fn new(instance_id: String, options: CodexSetupOptions, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let (auth, mut subscriptions) =
            watch("provider.auth.subscribe", &instance_id, |this: &mut Self| &mut this.auth, cx);
        let (install, more) = watch(
            "provider.install.subscribe",
            &instance_id,
            |this: &mut Self| &mut this.install,
            cx,
        );
        subscriptions.extend(more);
        subscriptions.push(cx.observe(&stores.config, |_, _, cx| cx.notify()));
        Self {
            instance_id,
            presentation: options.presentation,
            section: options.section,
            allow_existing_cli: options.allow_existing_cli,
            existing_cli_disabled: false,
            display_name: None,
            auto_start: options.auto_start,
            auto_start_handled: false,
            on_mode_change: options.on_mode_change,
            on_sign_in_cancelled: options.on_sign_in_cancelled,
            stores,
            auth,
            install,
            picker_open: false,
            picker_selection: None,
            requested_method: "chatgpt".into(),
            pending: false,
            awaiting: false,
            error: None,
            operation: 0,
            pending_install: None,
            pending_page: None,
            refreshed_flow: None,
            callback_help_open: false,
            inputs: HashMap::new(),
            callback_flow: String::new(),
            revealed: false,
            _subscriptions: subscriptions,
        }
    }

    /// Whether it was asked to start on its own and has not yet.
    pub fn auto_starting(&self) -> bool {
        self.auto_start && !self.auto_start_handled
    }

    /// The managed runtime's executable, for `CodexManagedRuntimeFields`.
    pub fn executable_path(&self) -> String {
        self.install
            .value
            .as_ref()
            .and_then(|i| str_field(i, "executablePath"))
            .unwrap_or_default()
            .to_owned()
    }

    fn provider(&self, cx: &App) -> Option<Value> {
        live_provider(&self.stores, &self.instance_id, cx)
    }

    fn enabled(&self, cx: &App) -> bool {
        let instance = self
            .stores
            .config
            .read(cx)
            .config
            .settings
            .pointer(&format!("/providerInstances/{}", self.instance_id))
            .cloned()
            .unwrap_or_else(|| json!({"driver": "codex"}));
        super::drivers::instance_enabled(&instance)
    }

    /// `run`: one command at a time; a failure shows in the card.
    fn run(
        &mut self,
        tag: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
    ) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let reply = self.stores.client.call_with_reply(tag, payload);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match result {
                    Ok(Ok(value)) => then(this, value, cx),
                    Ok(Err(error)) => this.error = Some(failure_text(&error, &t("Codex setup failed. Try again."))),
                    Err(_) => this.error = Some(t("Codex setup failed. Try again.")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn installed(&self) -> bool {
        self.install
            .value
            .as_ref()
            .and_then(|i| i.get("installedVersion"))
            .is_some_and(|v| !v.is_null())
    }

    fn update_available(&self) -> bool {
        let Some(install) = self.install.value.as_ref() else {
            return false;
        };
        self.installed()
            && str_field(install, "source") != Some("local")
            && str_field(install, "version").is_some()
            && str_field(install, "version") != str_field(install, "installedVersion")
    }

    fn install_active(&self) -> bool {
        running_install(self.install.value.as_ref().and_then(|i| str_field(i, "phase")))
    }

    fn phase(&self) -> &str {
        self.auth
            .value
            .as_ref()
            .and_then(|a| str_field(a, "phase"))
            .unwrap_or_default()
    }

    fn authenticated(&self, cx: &App) -> bool {
        self.provider(cx)
            .and_then(|p| p.pointer("/auth/status").and_then(Value::as_str).map(str::to_owned))
            .as_deref()
            == Some("authenticated")
    }

    fn flow_id(&self) -> Option<String> {
        self.auth
            .value
            .as_ref()
            .and_then(|a| str_field(a, "flowId"))
            .map(str::to_owned)
    }

    fn url(&self) -> Option<String> {
        let auth = self.auth.value.as_ref()?;
        let interaction = auth.get("interaction").filter(|i| i.is_object());
        if interaction.and_then(|i| str_field(i, "type")) == Some("browser") {
            interaction.and_then(|i| str_field(i, "url"))
        } else {
            str_field(auth, "authorizationUrl")
        }
        .map(str::to_owned)
    }

    fn methods(&self) -> Vec<Value> {
        self.auth
            .value
            .as_ref()
            .and_then(|a| a.get("methods"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    fn method_email(&self, id: &str) -> Option<String> {
        self.methods()
            .iter()
            .find(|m| str_field(m, "id") == Some(id))
            .and_then(|m| str_field(m, "accountEmail"))
            .map(str::to_owned)
    }

    fn has_saved_account(&self) -> bool {
        self.methods()
            .iter()
            .any(|m| str_field(m, "id").is_some_and(|id| id.starts_with("chatgpt-profile:")))
    }

    /// The `busy`/`unavailable` gates and the sign-in phase flags the controls read.
    fn flags(&self, cx: &App) -> Flags {
        let authenticated = self.authenticated(cx);
        let phase = self.phase().to_owned();
        let finishing = self.awaiting && !authenticated && phase == "succeeded";
        let waiting_for_state = self.awaiting && !authenticated && (self.auth.value.is_none() || phase == "idle");
        let auth_in_progress = finishing || waiting_for_state || matches!(phase.as_str(), "starting" | "waiting" | "verifying");
        let install_active = self.install_active();
        let starting_automatically = self.auto_start && !self.auto_start_handled;
        Flags {
            authenticated,
            finishing,
            waiting_for_state,
            install_active,
            starting_automatically,
            auth_active: starting_automatically || auth_in_progress || (self.pending && !install_active),
            unavailable: !self.enabled(cx) || self.pending,
            busy: self.pending || auth_in_progress || install_active,
            phase,
        }
    }

    /// `setup`: installs or updates the managed runtime first, then signs in.
    fn setup(&mut self, method: &str, cx: &mut Context<Self>) {
        let flags = self.flags(cx);
        if flags.unavailable || flags.busy {
            return;
        }
        self.operation += 1;
        let operation = self.operation;
        if self.installed() && !self.update_available() {
            self.sign_in(method, operation, cx);
            return;
        }
        let method = method.to_owned();
        let payload = json!({"instanceId": self.instance_id});
        self.run("provider.install.start", payload, cx, move |this, started, cx| {
            this.pending_install = Some((started, operation, method));
            this.react(cx);
        });
    }

    /// `signIn`: starts the flow, then opens its page once the flow waits on the browser.
    fn sign_in(&mut self, method: &str, operation: u64, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.requested_method = method.to_owned();
        let payload = json!({
            "instanceId": self.instance_id,
            "methodId": method,
            "callbackMode": "server",
        });
        self.run("provider.auth.start", payload, cx, move |this, started, cx| {
            this.awaiting = true;
            let Some(flow) = str_field(&started, "flowId").map(str::to_owned) else {
                return;
            };
            match settle_page(Some(&started), Some(&flow)) {
                Some(Some(url)) => cx.open_url(&url),
                Some(None) => {}
                None => this.pending_page = Some((flow, operation)),
            }
        });
    }

    fn abort(&mut self) {
        self.operation += 1;
        self.pending_install = None;
        self.pending_page = None;
    }

    fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.awaiting = false;
        let Some(flow) = self.flow_id() else { return };
        let payload = json!({"instanceId": self.instance_id, "flowId": flow});
        self.run("provider.auth.cancel", payload, cx, |_, _, _| {});
    }

    fn cancel_install(&mut self, cx: &mut Context<Self>) {
        let Some(operation) = self
            .install
            .value
            .as_ref()
            .and_then(|i| str_field(i, "operationId"))
            .map(str::to_owned)
        else {
            return;
        };
        self.abort();
        let payload = json!({"instanceId": self.instance_id, "operationId": operation});
        self.run("provider.install.cancel", payload, cx, |_, _, _| {});
    }

    /// The follow-ups the web runs as effects: settle a sign-in this client started, refresh
    /// the provider once it succeeds, carry an install on into sign-in, open the sign-in page,
    /// and start on its own when asked to.
    fn react(&mut self, cx: &mut Context<Self>) {
        let authenticated = self.authenticated(cx);
        let phase = self.phase().to_owned();
        if self.awaiting && (authenticated || matches!(phase.as_str(), "failed" | "cancelled")) {
            self.awaiting = false;
        }
        if self.awaiting && phase == "succeeded" && self.refreshed_flow != self.flow_id() {
            self.refreshed_flow = self.flow_id();
            self.stores
                .client
                .call("server.refreshProviders", json!({"instanceId": self.instance_id}));
        }
        if let Some((started, operation, method)) = self.pending_install.clone() {
            if operation != self.operation {
                self.pending_install = None;
            } else if let Some(ready) = settle_install(&started, self.install.value.as_ref()) {
                self.pending_install = None;
                if ready {
                    self.sign_in(&method, operation, cx);
                }
            }
        }
        if let Some((flow, operation)) = self.pending_page.clone() {
            if operation != self.operation {
                self.pending_page = None;
            } else if let Some(page) = settle_page(self.auth.value.as_ref(), Some(&flow)) {
                self.pending_page = None;
                if let Some(url) = page {
                    cx.open_url(&url);
                }
            }
        }
        let flags = self.flags(cx);
        let can_install = self
            .provider(cx)
            .and_then(|p| p.pointer("/setup/canInstall").and_then(Value::as_bool))
            == Some(true);
        if self.auto_start
            && !self.auto_start_handled
            && !flags.unavailable
            && !flags.busy
            && self.install.value.is_some()
            && can_install
        {
            self.auto_start_handled = true;
            self.auto_start = false;
            self.setup("chatgpt", cx);
        }
    }

    fn submit_callback(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self.flow_id() else { return };
        let value = self
            .inputs
            .get("callback")
            .map(|i| i.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if value.is_empty() {
            return;
        }
        let payload = json!({"instanceId": self.instance_id, "flowId": flow, "callbackUrl": value});
        self.run("provider.auth.complete", payload, cx, |this, _, _| {
            this.inputs.remove("callback");
        });
    }

    fn change_mode(&self, mode: &'static str, window: &mut Window, cx: &mut App) {
        if let Some(change) = self.on_mode_change.clone() {
            change(mode, window, cx);
        }
    }

    /// `runtimeDescription`.
    fn runtime_description(&self) -> String {
        let install = self.install.value.as_ref();
        let phase = install.and_then(|i| str_field(i, "phase"));
        let local = install.and_then(|i| str_field(i, "source")) == Some("local");
        let version = install.and_then(|i| str_field(i, "installedVersion"));
        match phase {
            Some("downloading") => {
                let downloaded = install
                    .and_then(|i| i.get("downloadedBytes"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                match install.and_then(|i| i.get("totalBytes")).and_then(Value::as_u64) {
                    None => t_with("Downloading {downloaded} MB.", &[("downloaded", &megabytes(downloaded))]),
                    Some(total) => t_with(
                        "Downloading {downloaded} of {total} MB.",
                        &[("downloaded", &megabytes(downloaded)), ("total", &megabytes(total))],
                    ),
                }
            }
            Some("extracting") => t("Installing Codex."),
            Some("verifying") => t("Checking Codex."),
            _ if self.installed() => match (version, local) {
                (Some(v), true) => t_with("Using your installed Codex · v{version}.", &[("version", v)]),
                (Some(v), false) => t_with("Managed by T3 Code · v{version}.", &[("version", v)]),
                (None, true) => t("Using your installed Codex."),
                (None, false) => t("Managed by T3 Code."),
            },
            _ => install
                .and_then(|i| str_field(i, "message"))
                .map(str::to_owned)
                .unwrap_or_else(|| t("T3 Code downloads and manages Codex for you.")),
        }
    }

    fn email_text(&self, email: &str, period: bool, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let mut link = Some(redacted_email(
            SharedString::from(format!("{}-codex-email", self.instance_id)),
            email,
            self.revealed,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.revealed = !this.revealed;
                    cx.notify();
                });
            },
            cx,
        ));
        let key = if period {
            "Signed in as <RedactedSensitiveText/>."
        } else {
            "Signed in as <RedactedSensitiveText/>"
        };
        h_flex()
            .min_w_0()
            .flex_wrap()
            .children(t_parts(key).into_iter().map(|part| match part {
                Rich::Text(text) => div().child(text.replace(' ', "\u{a0}")).into_any_element(),
                _ => link.take().map_or_else(|| div().into_any_element(), IntoElement::into_any_element),
            }))
            .into_any_element()
    }

    /// `accountDescription`.
    fn account_description(&self, flags: &Flags, cx: &mut Context<Self>) -> AnyElement {
        if flags.finishing {
            return t("Finishing sign-in...").into_any_element();
        }
        if flags.install_active {
            return self.runtime_description().into_any_element();
        }
        if flags.auth_active || matches!(flags.phase.as_str(), "failed" | "cancelled") {
            let requested = self.method_email(&self.requested_method.clone());
            return match requested.filter(|_| flags.phase == "waiting") {
                Some(email) => t_with("Continue as {email} on OpenAI.", &[("email", &email)]).into_any_element(),
                None => self
                    .auth
                    .value
                    .as_ref()
                    .and_then(|a| str_field(a, "message"))
                    .map_or_else(|| t("Finish signing in in your browser."), str::to_owned)
                    .into_any_element(),
            };
        }
        if flags.authenticated {
            let email = self.signed_in_email(cx);
            return match email {
                Some(email) => self.email_text(&email, true, cx),
                None => t("Signed in with ChatGPT.").into_any_element(),
            };
        }
        self.method_email("chatgpt")
            .unwrap_or_else(|| t("Use your ChatGPT subscription."))
            .into_any_element()
    }

    fn signed_in_email(&self, cx: &App) -> Option<String> {
        self.provider(cx)
            .and_then(|p| p.pointer("/auth/email").and_then(Value::as_str).map(str::trim).map(str::to_owned))
            .filter(|e| !e.is_empty())
    }

    /// `waitingControl`: opens the sign-in page while the flow waits on the browser.
    fn waiting_control(&self, flags: &Flags, cx: &mut Context<Self>) -> AnyElement {
        let url = self.url();
        let enabled = url.is_some() && flags.phase == "waiting";
        let label = if flags.finishing {
            t("Finishing sign-in...")
        } else if flags.phase == "waiting" || self.presentation == Presentation::Onboarding {
            t("Open sign-in page")
        } else {
            t("Signing in...")
        };
        kit::outline_button(SharedString::from(format!("{}-codex-open-page", self.instance_id)), None, label, enabled, cx)
            .when(self.presentation == Presentation::Onboarding, |b| b.min_w(px(176.)).justify_center())
            .when_some(url.filter(|_| enabled), |b, url| b.on_click(move |_, _, cx| cx.open_url(&url)))
            .into_any_element()
    }

    /// `callbackCompletion`: pasting the final localhost page's URL when the return fails.
    fn callback_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let url = self.url()?;
        if self.phase() != "waiting" {
            return None;
        }
        let theme = cx.theme().clone();
        let flow = self.flow_id().unwrap_or_default();
        if flow != self.callback_flow {
            self.callback_flow = flow;
            self.inputs.remove("callback");
        }
        let (input, subscription) = live_input(
            &mut self.inputs,
            "callback",
            true,
            &t("Paste the URL from the sign-in tab"),
            Self::submit_callback,
            window,
            cx,
        );
        if let Some(subscription) = subscription {
            self._subscriptions.push(subscription);
        }
        let filled = !input.read(cx).value().trim().is_empty();
        let enabled = !self.pending && filled;
        let id = self.instance_id.clone();
        Some(
            v_flex()
                .w_full()
                .gap_3()
                .tw_xs()
                .line_height(px(19.5))
                .text_color(theme.muted_foreground)
                .child(t_jsx("If sign-in doesn't return to T3 Code, paste the URL from the final localhost page."))
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(crate::ui::settings::panes::wide_input(&input, cx)))
                        .child(
                            dialog::button_with(SharedString::from(format!("{id}-callback-connect")), None, t_jsx("Connect"), Variant::Outline, enabled, cx)
                                .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit_callback(window, cx)))),
                        ),
                )
                .child(
                    h_flex().child(
                        kit::ghost_button(SharedString::from(format!("{id}-try-browser")), None, 14., t_jsx("Try sign-in in your browser"), cx)
                            .child(lucide(Lucide::ExternalLink).size(px(14.)))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
                )
                .into_any_element(),
        )
    }

    /// `CodexSignInDescription`, as the "Having trouble signing in?" toggle when `toggle`.
    fn sign_in_description(&self, label: Option<String>, toggle: bool, cx: &mut Context<Self>) -> AnyElement {
        let label = label.unwrap_or_else(|| t("Complete sign-in in your browser."));
        if !toggle {
            return div().line_height(px(19.5)).child(label).into_any_element();
        }
        let open = self.callback_help_open;
        h_flex()
            .id(SharedString::from(format!("{}-sign-in-help", self.instance_id)))
            .gap(px(6.))
            .line_height(px(19.5))
            .cursor_pointer()
            .child(label)
            .child(
                lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight })
                    .size(px(12.))
                    .flex_none(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.callback_help_open = !this.callback_help_open;
                cx.notify();
            }))
            .into_any_element()
    }

    /// `ChatGptAccountPicker`: which saved ChatGPT connection to reconnect, or another account.
    fn render_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.picker_open {
            return None;
        }
        let theme = cx.theme().clone();
        let flags = self.flags(cx);
        let disabled = flags.unavailable || flags.busy;
        let profiles: Vec<Value> = self
            .methods()
            .into_iter()
            .filter(|m| str_field(m, "id").is_some_and(|id| id.starts_with("chatgpt-profile:")))
            .collect();
        let selected = match &self.picker_selection {
            Some(s) if s == "chatgpt-change-account" => s.clone(),
            selection => profiles
                .iter()
                .find(|p| str_field(p, "id") == selection.as_deref())
                .or(profiles.first())
                .and_then(|p| str_field(p, "id"))
                .unwrap_or("chatgpt-change-account")
                .to_owned(),
        };
        let mut options: Vec<(String, String)> = profiles
            .iter()
            .filter_map(|p| Some((str_field(p, "id")?.to_owned(), str_field(p, "name")?.to_owned())))
            .collect();
        options.push(("chatgpt-change-account".into(), t_jsx("Use a different account")));
        let radios = options.into_iter().map(|(id, name)| {
            let checked = id == selected;
            let pick = id.clone();
            h_flex()
                .id(SharedString::from(format!("chatgpt-account-{id}")))
                .gap_3()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .px_3()
                .py_3()
                .tw_sm()
                .cursor_pointer()
                .when(disabled, |d| d.opacity(0.64))
                .child(radio(checked, cx))
                .child(div().min_w_0().font_weight(FontWeight::MEDIUM).child(name))
                .when(!disabled, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        this.picker_selection = Some(pick.clone());
                        cx.notify();
                    }))
                })
        });
        let removable = profiles
            .iter()
            .find(|p| str_field(p, "id") == Some(selected.as_str()))
            .and_then(|p| p.get("canRemove"))
            .and_then(Value::as_bool)
            == Some(true);
        let (remove_id, select_id) = (selected.clone(), selected.clone());
        let size = window.viewport_size();
        let close = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.picker_open = false;
            cx.notify();
        });
        let popup = dialog::popup("chatgpt-account-picker", 512., cx)
            .child(dialog::header(
                t_jsx("Reconnect ChatGPT"),
                Some(t_jsx("On OpenAI, sign in with the account you choose here.").into()),
                cx,
            ))
            .child(div().px_6().pb_6().child(v_flex().gap_3().children(radios)))
            .children(self.error.clone().map(|error| {
                div().px_6().pb_3().tw_sm().text_color(theme.danger).child(error)
            }))
            .child(
                dialog::footer(cx)
                    .when(removable, |d| {
                        d.child(
                            dialog::button_with("chatgpt-remove-connection", None, t_jsx("Remove connection"), Variant::Ghost, !disabled, cx)
                                .when(!disabled, |b| {
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        let payload = json!({"instanceId": this.instance_id, "methodId": remove_id});
                                        this.run("provider.auth.removeMethod", payload, cx, |_, _, _| {});
                                    }))
                                })
                        )
                    })
                    .child(
                        chatgpt_button("chatgpt-picker-connect", t("Continue with ChatGPT"), false, !disabled, cx)
                            .when(!disabled, |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.picker_open = false;
                                    let known = this.methods().iter().any(|m| str_field(m, "id") == Some(select_id.as_str()));
                                    let method = if known { select_id.clone() } else { "chatgpt-change-account".into() };
                                    this.setup(&method, cx);
                                }))
                            }),
                    ),
            );
        Some(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div().w(size.width).h(size.height).child(
                        dialog::overlay("chatgpt-account-picker-overlay", cx)
                            .on_click(close)
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if event.keystroke.key == "escape" {
                                    cx.stop_propagation();
                                    this.picker_open = false;
                                    cx.notify();
                                }
                            }))
                            .child(popup),
                    ),
                ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// The settings presentation: the ChatGPT account row and what hangs under it.
    fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let flags = self.flags(cx);
        let id = self.instance_id.clone();
        let provider = self.provider(cx);
        let can_install = provider.as_ref().and_then(|p| p.pointer("/setup/canInstall")).and_then(Value::as_bool) == Some(true);
        let can_auth = provider.as_ref().and_then(|p| p.pointer("/setup/canAuthenticate")).and_then(Value::as_bool) == Some(true);
        let saved = self.has_saved_account();
        let mut controls: Vec<AnyElement> = Vec::new();
        if flags.auth_active {
            controls.push(self.waiting_control(&flags, cx));
            if !flags.finishing {
                let enabled = !self.pending;
                controls.push(
                    sm_button(SharedString::from(format!("{id}-codex-cancel")), t_jsx("Cancel"), Variant::Ghost, enabled, cx)
                        .when(enabled, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| {
                                if this.flow_id().is_none() {
                                    return;
                                }
                                this.abort();
                                this.cancel_sign_in(cx);
                                if let Some(cancelled) = this.on_sign_in_cancelled.clone() {
                                    cancelled(window, cx);
                                }
                            }))
                        })
                        .into_any_element(),
                );
            }
        } else if flags.install_active {
            let enabled = !self.pending;
            controls.push(
                sm_button(SharedString::from(format!("{id}-codex-cancel-install")), t_jsx("Cancel"), Variant::Ghost, enabled, cx)
                    .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.cancel_install(cx))))
                    .into_any_element(),
            );
        } else if flags.authenticated {
            let enabled = !flags.unavailable && !flags.busy;
            if self.update_available() {
                controls.push(
                    kit::outline_button(SharedString::from(format!("{id}-codex-update")), None, t_jsx("Update Codex"), enabled, cx)
                        .when(enabled, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let payload = json!({"instanceId": this.instance_id});
                                this.run("provider.install.start", payload, cx, |_, _, _| {});
                            }))
                        })
                        .into_any_element(),
                );
            }
            controls.push(
                kit::outline_button(SharedString::from(format!("{id}-codex-change")), None, t_jsx("Change account"), enabled, cx)
                    .when(enabled, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.picker_open = true;
                            cx.notify();
                        }))
                    })
                    .into_any_element(),
            );
            controls.push(
                sm_button(SharedString::from(format!("{id}-codex-disconnect")), t_jsx("Disconnect"), Variant::Ghost, enabled, cx)
                    .when(enabled, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            let payload = json!({"instanceId": this.instance_id});
                            this.run("provider.auth.logout", payload, cx, |_, _, _| {});
                        }))
                    })
                    .into_any_element(),
            );
        } else {
            let enabled = !flags.unavailable && !flags.busy && if self.installed() { can_auth } else { can_install };
            let label = if self.pending {
                t("Setting up...")
            } else if saved {
                t("Reconnect account")
            } else {
                t("Continue with ChatGPT")
            };
            controls.push(
                chatgpt_button(SharedString::from(format!("{id}-codex-connect")), label, true, enabled, cx)
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            if saved {
                                this.picker_open = true;
                                cx.notify();
                            } else {
                                this.setup("chatgpt", cx);
                            }
                        }))
                    })
                    .into_any_element(),
            );
            if saved {
                let enabled = !flags.unavailable && !flags.busy;
                controls.push(
                    sm_button(SharedString::from(format!("{id}-codex-other")), t_jsx("Use a different account"), Variant::Ghost, enabled, cx)
                        .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.setup("chatgpt-change-account", cx))))
                        .into_any_element(),
                );
            }
            if self.allow_existing_cli {
                let enabled = !flags.busy;
                controls.push(
                    sm_button(SharedString::from(format!("{id}-codex-existing")), t_jsx("Use existing CLI"), Variant::Ghost, enabled, cx)
                        .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.change_mode("existing", window, cx))))
                        .into_any_element(),
                );
            }
        }
        let description = self.account_description(&flags, cx);
        let mut rows = vec![
            kit::row(format!("{id}-chatgpt-account"), t("ChatGPT account"))
                .desc(description)
                .control(h_flex().max_w(px(352.)).flex_wrap().justify_end().gap_2().children(controls))
                .into_any_element(),
        ];
        if flags.authenticated {
            rows.push(
                h_flex()
                    .justify_end()
                    .px_4()
                    .py_1()
                    .child(
                        sm_button(SharedString::from(format!("{id}-codex-usage")), t_jsx("Manage usage"), Variant::GhostMuted, true, cx)
                            .child(lucide(Lucide::ExternalLink).size(px(14.)))
                            .on_click(|_, _, cx| cx.open_url(CHATGPT_USAGE_URL)),
                    )
                    .into_any_element(),
            );
        }
        if let Some(warning) = self.logout_warning() {
            rows.push(div().px_4().py_2().tw_xs().text_color(theme.muted_foreground).child(warning).into_any_element());
        }
        if let Some(completion) = self.callback_completion(window, cx) {
            let mut fallback = v_flex()
                .gap_3()
                .tw_xs()
                .line_height(px(19.5))
                .text_color(theme.muted_foreground)
                .child(self.sign_in_description(Some(t("Having trouble signing in?")), true, cx));
            if self.callback_help_open {
                fallback = fallback.child(div().w_full().border_t_1().border_color(theme.border.opacity(0.5)).pt_3().child(completion));
            }
            rows.push(div().px_4().py_3().child(fallback).into_any_element());
        }
        let install_failed = self.install.value.as_ref().and_then(|i| str_field(i, "phase")) == Some("failed");
        let error = self.error.clone().or_else(|| {
            install_failed.then(|| {
                self.install
                    .value
                    .as_ref()
                    .and_then(|i| str_field(i, "message"))
                    .map_or_else(|| t("Could not read Codex setup status. Reconnect and try again."), str::to_owned)
            })
        });
        if let Some(error) = error {
            rows.push(div().px_4().py_2().tw_xs().text_color(theme.danger).child(error).into_any_element());
        }
        rows
    }

    fn logout_warning(&self) -> Option<String> {
        let auth = self.auth.value.as_ref()?;
        (str_field(auth, "phase") == Some("idle"))
            .then(|| str_field(auth, "message").filter(|m| m.starts_with("Signed out locally.")))
            .flatten()
            .map(str::to_owned)
    }

    /// The onboarding presentation: `CodexWelcomeCard`.
    fn render_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let flags = self.flags(cx);
        let id = self.instance_id.clone();
        let provider = self.provider(cx);
        let can_install = provider.as_ref().and_then(|p| p.pointer("/setup/canInstall")).and_then(Value::as_bool) == Some(true);
        let can_auth = provider.as_ref().and_then(|p| p.pointer("/setup/canAuthenticate")).and_then(Value::as_bool) == Some(true);
        let saved = self.has_saved_account();
        let completion = self.callback_completion(window, cx);
        let description: AnyElement = if flags.install_active {
            self.runtime_description().into_any_element()
        } else if flags.authenticated {
            match self.signed_in_email(cx) {
                Some(email) => self.email_text(&email, true, cx),
                None => t("Connected to ChatGPT.").into_any_element(),
            }
        } else if completion.is_some() {
            self.sign_in_description(None, true, cx)
        } else if flags.starting_automatically
            || flags.waiting_for_state
            || matches!(flags.phase.as_str(), "starting" | "waiting")
            || (self.pending && !flags.install_active)
        {
            self.sign_in_description(None, false, cx)
        } else if flags.auth_active || matches!(flags.phase.as_str(), "failed" | "cancelled") {
            self.account_description(&flags, cx)
        } else {
            t("Code with your ChatGPT subscription.").into_any_element()
        };
        let control: AnyElement = if flags.authenticated && !flags.busy {
            ready_badge(cx)
        } else if flags.auth_active {
            self.waiting_control(&flags, cx)
        } else {
            let enabled = !flags.unavailable && !flags.busy && if self.installed() { can_auth } else { can_install };
            let label = if flags.install_active || self.pending {
                t("Setting up...")
            } else if saved {
                t("Reconnect account")
            } else {
                t("Continue with ChatGPT")
            };
            chatgpt_button(SharedString::from(format!("{id}-welcome-connect")), label, true, enabled, cx)
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        if saved {
                            this.picker_open = true;
                            cx.notify();
                        } else {
                            this.setup("chatgpt", cx);
                        }
                    }))
                })
                .into_any_element()
        };
        let secondary: Option<AnyElement> = if (flags.auth_active && !flags.finishing) || flags.install_active {
            let enabled = !self.pending;
            Some(
                sm_button(SharedString::from(format!("{id}-welcome-cancel")), t_jsx("Cancel"), Variant::GhostMuted, enabled, cx)
                    .when(enabled, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            let auth_active = this.flags(cx).auth_active;
                            this.abort();
                            if auth_active && this.flow_id().is_some() {
                                this.cancel_sign_in(cx);
                            } else {
                                this.cancel_install(cx);
                            }
                        }))
                    })
                    .into_any_element(),
            )
        } else if !flags.auth_active && !flags.authenticated && saved {
            let enabled = !flags.unavailable && !flags.busy;
            Some(
                sm_button(SharedString::from(format!("{id}-welcome-other")), t_jsx("Use a different account"), Variant::GhostMuted, enabled, cx)
                    .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.setup("chatgpt-change-account", cx))))
                    .into_any_element(),
            )
        } else if !flags.auth_active && !flags.authenticated && self.allow_existing_cli {
            let enabled = !flags.busy && !self.existing_cli_disabled;
            Some(
                sm_button(SharedString::from(format!("{id}-welcome-existing")), t_jsx("Use existing CLI"), Variant::GhostMuted, enabled, cx)
                    .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.change_mode("existing", window, cx))))
                    .into_any_element(),
            )
        } else {
            None
        };
        let error = self.logout_warning().or_else(|| self.error.clone()).or_else(|| {
            (self.install.value.as_ref().and_then(|i| str_field(i, "phase")) == Some("failed"))
                .then(|| self.install.value.as_ref().and_then(|i| str_field(i, "message")).map(str::to_owned))
                .flatten()
        });
        let mut footer: Vec<AnyElement> = Vec::new();
        if let Some(completion) = completion.filter(|_| self.callback_help_open) {
            footer.push(div().w_full().border_t_1().border_color(theme.border.opacity(0.5)).pt_3().child(completion).into_any_element());
        }
        if let Some(error) = error {
            footer.push(div().tw_xs().text_color(theme.danger).child(error).into_any_element());
        }
        let title = self
            .display_name
            .clone()
            .or_else(|| provider.as_ref().and_then(|p| str_field(p, "displayName")).map(str::to_owned))
            .unwrap_or_else(|| "Codex".into());
        welcome_card(title, description, Some(control), secondary, footer, cx)
    }
}

struct Flags {
    authenticated: bool,
    finishing: bool,
    waiting_for_state: bool,
    install_active: bool,
    starting_automatically: bool,
    auth_active: bool,
    unavailable: bool,
    busy: bool,
    phase: String,
}

/// The "Ready" mark of a set-up card.
fn ready_badge(cx: &App) -> AnyElement {
    let success = crate::theme::extra(cx).success_foreground;
    h_flex()
        .gap(px(6.))
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(success)
        .child(lucide(Lucide::Check).size(px(14.)).text_color(success))
        .child(t_jsx("Ready"))
        .into_any_element()
}

/// `Radio`: a 16px ring, filled primary with a dot when checked.
fn radio(checked: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_4()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if checked { theme.primary } else { theme.input })
        .bg(if checked { theme.primary } else { theme.background })
        .when(!checked, |d| d.shadow(kit::shadow_xs()))
        .when(checked, |d| d.child(div().size(px(6.)).rounded_full().bg(theme.primary_foreground)))
}

/// `CodexWelcomeCard`.
pub fn welcome_card(
    title: String,
    description: AnyElement,
    control: Option<AnyElement>,
    secondary: Option<AnyElement>,
    footer: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    v_flex()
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
                .child(
                    svg()
                        .path("app-icons/OpenAI.svg")
                        .size(px(20.))
                        .flex_none()
                        .text_color(theme.foreground),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(title),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .tw_xs()
                                .line_height(px(19.5))
                                .text_color(theme.muted_foreground)
                                .child(description),
                        ),
                )
                .when(control.is_some() || secondary.is_some(), |d| {
                    d.child(
                        h_flex()
                            .flex_none()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .children(secondary)
                            .children(control),
                    )
                }),
        )
        .when(!footer.is_empty(), |d| {
            d.child(h_flex().ml_8().mt_2().flex_wrap().gap_2().children(footer))
        })
        .into_any_element()
}

impl Render for CodexSetup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.react(cx);
        let theme = cx.theme().clone();
        let divider = theme.border.opacity(0.5);
        let can_auth = self
            .provider(cx)
            .and_then(|p| p.pointer("/setup/canAuthenticate").and_then(Value::as_bool))
            == Some(true);
        let picker = self.render_picker(window, cx);
        if self.section && !can_auth {
            let id = self.instance_id.clone();
            let content = match self.presentation {
                Presentation::Settings => kit::row(format!("{id}-chatgpt-account"), t("ChatGPT account"))
                    .desc(t("Preparing sign-in."))
                    .into_any_element(),
                Presentation::Onboarding => {
                    let title = self
                        .display_name
                        .clone()
                        .or_else(|| self.provider(cx).as_ref().and_then(|p| str_field(p, "displayName")).map(str::to_owned))
                        .unwrap_or_else(|| "Codex".into());
                    let description = self.sign_in_description(None, false, cx);
                    welcome_card(
                        title,
                        description,
                        Some(
                            kit::outline_button(SharedString::from(format!("{id}-welcome-open")), None, t_jsx("Open sign-in page"), false, cx)
                                .min_w(px(176.))
                                .justify_center()
                                .into_any_element(),
                        ),
                        Some(sm_button(SharedString::from(format!("{id}-welcome-cancel-idle")), t_jsx("Cancel"), Variant::GhostMuted, false, cx).into_any_element()),
                        Vec::new(),
                        cx,
                    )
                }
            };
            return div().child(content).children(picker);
        }
        match self.presentation {
            Presentation::Onboarding => div().child(self.render_onboarding(window, cx)).children(picker),
            Presentation::Settings => {
                let rows = self.render_settings(window, cx);
                div()
                    .children(rows.into_iter().enumerate().map(|(index, row)| {
                        div()
                            .when(index > 0, |d| d.border_t_1().border_color(divider))
                            .child(row)
                    }))
                    .children(picker)
            }
        }
    }
}

/// What `AddManagedCodexAccountDialog` tells its host.
pub enum CodexAccountEvent {
    Closed,
    /// The new instance's id, once created; the dialog then runs its own sign-in.
    Created(String),
}

/// `AddManagedCodexAccountDialog`: names a new ChatGPT-managed Codex instance, creates it, and
/// runs its managed setup until the account connects.
pub struct AddCodexAccountDialog {
    stores: Stores,
    name: Entity<InputState>,
    instance_id: Option<String>,
    display_name: String,
    pending: bool,
    setup: Option<Entity<CodexSetup>>,
    focus: FocusHandle,
    closed: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CodexAccountEvent> for AddCodexAccountDialog {}

impl AddCodexAccountDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(t("e.g. Personal or Work"));
            state.set_value(t_ctx("Personal", "default name for a ChatGPT account"), window, cx);
            state
        });
        let subscriptions = vec![
            cx.subscribe_in(&name, window, |this, _, event: &gpui_kit::component::input::InputEvent, window, cx| {
                match event {
                    gpui_kit::component::input::InputEvent::Change => cx.notify(),
                    gpui_kit::component::input::InputEvent::PressEnter { .. } => this.create_account(window, cx),
                    _ => {}
                }
            }),
            cx.observe_in(&stores.config, window, |this, _, window, cx| this.config_changed(window, cx)),
        ];
        let focus = cx.focus_handle();
        name.update(cx, |state, cx| state.focus(window, cx));
        Self {
            stores,
            name,
            instance_id: None,
            display_name: String::new(),
            pending: false,
            setup: None,
            focus,
            closed: false,
            _subscriptions: subscriptions,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.closed {
            self.closed = true;
            cx.emit(CodexAccountEvent::Closed);
        }
    }

    /// Mounts the setup once the new instance reports setup, and closes once it connects.
    fn config_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.instance_id.clone() else { return };
        let provider = live_provider(&self.stores, &id, cx);
        if uses_chatgpt_sharing(provider.as_ref()) {
            self.close(cx);
            return;
        }
        let has_setup = provider.as_ref().is_some_and(|p| p.get("setup").is_some_and(|s| s.is_object()));
        if has_setup && self.setup.is_none() {
            let view = cx.entity().downgrade();
            let cancelled: Hook = Rc::new(move |_, cx| {
                let _ = view.update(cx, |this, cx| this.close(cx));
            });
            let setup = cx.new(|cx| {
                CodexSetup::new(
                    id.clone(),
                    CodexSetupOptions {
                        presentation: Presentation::Settings,
                        section: false,
                        allow_existing_cli: false,
                        auto_start: true,
                        on_mode_change: None,
                        on_sign_in_cancelled: Some(cancelled),
                    },
                    cx,
                )
            });
            self.setup = Some(setup);
        }
        let _ = window;
        cx.notify();
    }

    fn create_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if self.pending || name.is_empty() || self.instance_id.is_some() {
            return;
        }
        self.pending = true;
        let id = format!("codex_{}", uuid::Uuid::new_v4());
        let display_name = format!("ChatGPT - {name}");
        let mut instances = self
            .stores
            .config
            .read(cx)
            .config
            .settings
            .get("providerInstances")
            .cloned()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        instances[&id] = json!({
            "driver": "codex",
            "displayName": display_name,
            "enabled": true,
            "config": {"enabled": true, "setupMode": "managed"},
        });
        let reply = self
            .stores
            .client
            .call_with_reply("server.updateSettings", json!({"patch": {"providerInstances": instances}}));
        let stores = self.stores.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pending = false;
                match result {
                    Ok(Ok(_)) => {
                        this.display_name = display_name;
                        this.instance_id = Some(id.clone());
                        cx.emit(CodexAccountEvent::Created(id));
                        this.config_changed(window, cx);
                    }
                    Ok(Err(error)) => {
                        stores.show_toast(
                            crate::model::toast::Toast::error("Add ChatGPT account").error_description(error),
                            cx,
                        );
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// `MultipleAccountsNote` for Codex: shown when the environment already has one signed in.
fn multiple_accounts_note(stores: &Stores, cx: &App) -> Option<AnyElement> {
    let signed_in = stores.config.read(cx).config.providers.iter().any(|p| {
        p.driver == "codex" && p.raw.pointer("/auth/status").and_then(Value::as_str) == Some("authenticated")
    });
    if !signed_in {
        return None;
    }
    let theme = cx.theme();
    let info = crate::theme::extra(cx).info_foreground;
    let foreground = theme.foreground;
    Some(
        h_flex()
            .items_start()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(info.opacity(0.32))
            .bg(info.opacity(0.04))
            .px(px(14.))
            .py_3()
            .tw_sm()
            .child(h_flex().h(px(20.)).child(lucide(Lucide::Info).size(px(16.)).text_color(info)))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .text_color(theme.muted_foreground)
                    .children(
                        rich_runs("We do not recommend managing multiple {1} accounts in T3 Code. <a>More info</a>", &["Codex"])
                            .into_iter()
                            .map(|(text, link)| {
                                if link {
                                    div()
                                        .id("multiple-accounts-more")
                                        .underline()
                                        .cursor_pointer()
                                        .hover(move |s| s.text_color(foreground))
                                        .child(text)
                                        .on_click(|_, _, cx| cx.open_url(MULTIPLE_ACCOUNTS_FAQ_URL))
                                        .into_any_element()
                                } else {
                                    div().child(text.replace(' ', "\u{a0}")).into_any_element()
                                }
                            }),
                    ),
            )
            .into_any_element(),
    )
}

impl Render for AddCodexAccountDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let name = self.name.read(cx).value().trim().to_owned();
        let title = if self.instance_id.is_some() {
            self.display_name.clone()
        } else {
            t("Add ChatGPT account")
        };
        let panel: AnyElement = match (&self.instance_id, &self.setup) {
            (Some(_), Some(setup)) => setup.clone().into_any_element(),
            (Some(_), None) => kit::row("codex-runtime", t("Codex runtime"))
                .desc(t("Preparing managed setup."))
                .into_any_element(),
            (None, _) => v_flex()
                .gap_3()
                .child(
                    kit::row("codex-account-name", t("Account name"))
                        .desc(t("Shown in the provider list and model picker."))
                        .control(div().w(px(256.)).child(crate::ui::settings::panes::wide_input(&self.name, cx))),
                )
                .children(multiple_accounts_note(&self.stores, cx))
                .into_any_element(),
        };
        let footer = if self.instance_id.is_some() {
            h_flex().child(
                dialog::button("codex-account-later", None, t_jsx("Finish later"), Variant::Outline, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
        } else {
            let enabled = !self.pending && !name.is_empty();
            h_flex()
                .gap_2()
                .child(
                    dialog::button_with("codex-account-cancel", None, t_jsx("Cancel"), Variant::Outline, !self.pending, cx)
                        .when(!self.pending, |b| b.on_click(cx.listener(|this, _, _, cx| this.close(cx)))),
                )
                .child(
                    dialog::button_with(
                        "codex-account-continue",
                        None,
                        if self.pending { t("Adding account…") } else { t("Continue") },
                        Variant::Primary,
                        enabled,
                        cx,
                    )
                    .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.create_account(window, cx)))),
                )
        };
        dialog::overlay("codex-account-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(
                dialog::popup("codex-account-popup", 768., cx)
                    .child(
                        v_flex()
                            .gap_2()
                            .p_6()
                            .pb_3()
                            .child(div().tw(20., 27.5).font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(div().tw_sm().text_color(theme.muted_foreground).child(t(
                                "Each account has its own Codex instance and sign-in. Choose the other account on the sign-in page.",
                            ))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .px_6()
                            .py_5()
                            .bg(if dark { white().opacity(0.02) } else { theme.background.opacity(0.8) })
                            .border_t_1()
                            .border_b_1()
                            .border_color(if dark { white().opacity(0.05) } else { black().opacity(0.05) })
                            .child(panel),
                    )
                    .child(h_flex().justify_end().px_6().py_4().child(footer)),
            )
    }
}

impl SettingsView {
    fn codex_setup_entity(&mut self, row: &InstanceRow, window: &mut Window, cx: &mut Context<Self>) -> Entity<CodexSetup> {
        let id = row.instance_id.clone();
        if let Some(setup) = self.providers.codex.setups.get(&id) {
            return setup.clone();
        }
        let (view, mode_id) = (cx.entity().downgrade(), id.clone());
        let on_mode_change: ModeChange = Rc::new(move |mode, _, cx| {
            let _ = view.update(cx, |this, cx| {
                let Some(row) = this.providers_row(&mode_id, cx) else { return };
                let instance = row.instance();
                let mut config = instance.get("config").filter(|c| c.is_object()).cloned().unwrap_or_else(|| json!({}));
                config["enabled"] = json!(true);
                config["setupMode"] = json!(mode);
                let mut next = instance.clone();
                next["enabled"] = json!(true);
                next["config"] = config;
                this.persist_instance(&mode_id, next, json!({}), cx);
            });
        });
        let _ = window;
        let setup = cx.new(|cx| {
            CodexSetup::new(
                id.clone(),
                CodexSetupOptions {
                    presentation: Presentation::Settings,
                    section: true,
                    allow_existing_cli: true,
                    auto_start: false,
                    on_mode_change: Some(on_mode_change),
                    on_sign_in_cancelled: None,
                },
                cx,
            )
        });
        self.providers.codex.setups.insert(id, setup.clone());
        setup
    }

    fn providers_row(&self, instance_id: &str, cx: &App) -> Option<InstanceRow> {
        super::instance_rows(self.settings(cx), &self.provider_values(cx), Some(instance_id))
            .into_iter()
            .find(|r| r.instance_id == instance_id)
    }

    /// `CodexSetupSection` for a managed Codex instance, as the Setup section's rows.
    pub(crate) fn render_codex_setup(
        &mut self,
        row: &InstanceRow,
        _live: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        vec![self.codex_setup_entity(row, window, cx).into_any_element()]
    }

    /// `CodexManagedRuntimeFields`, in place of the settings form, for a managed Codex.
    pub(crate) fn render_codex_runtime(
        &mut self,
        row: &InstanceRow,
        live: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        let executable = self.codex_setup_entity(row, window, cx).read(cx).executable_path();
        let paths = live.and_then(|p| p.get("runtimePaths")).filter(|p| p.is_object());
        let home = paths.and_then(|p| str_field(p, "homePath")).unwrap_or_default().to_owned();
        let shadow = paths.and_then(|p| str_field(p, "shadowHomePath")).map(str::to_owned);
        let id = &row.instance_id;
        Some(vec![
            kit::row(format!("{id}-runtime-binary"), t("Binary path"))
                .desc(t("Selected by T3 Code."))
                .control(read_only_field(&executable, &t("Not installed"), cx))
                .into_any_element(),
            kit::row(format!("{id}-runtime-home"), t("CODEX_HOME path"))
                .desc(t("Shared Codex config, sessions, and state."))
                .control(read_only_field(&home, &t_ctx("Unavailable", "path cannot be read"), cx))
                .into_any_element(),
            kit::row(format!("{id}-runtime-shadow"), t("Shadow home path"))
                .desc(if shadow.is_some() {
                    t("Account-specific home sharing the Codex state above.")
                } else {
                    t("This instance uses the shared Codex home directly.")
                })
                .control(read_only_field(
                    shadow.as_deref().unwrap_or_default(),
                    &if paths.is_some() { t("Not used") } else { t_ctx("Unavailable", "path cannot be read") },
                    cx,
                ))
                .into_any_element(),
        ])
    }

    /// Opens Add ChatGPT account over Settings.
    pub(crate) fn open_codex_account_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| AddCodexAccountDialog::new(window, cx));
        let subscription = cx.subscribe_in(&dialog, window, |this, _, event: &CodexAccountEvent, window, cx| {
            match event {
                CodexAccountEvent::Closed => {
                    this.providers.codex.account = None;
                    this.focus.focus(window, cx);
                }
                CodexAccountEvent::Created(id) => this.providers.selected = Some(id.clone()),
            }
            cx.notify();
        });
        self.providers.codex.account = Some((dialog, subscription));
        cx.notify();
    }

    pub(super) fn render_codex_dialog(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.providers
            .codex
            .account
            .as_ref()
            .map(|(dialog, _)| dialog.clone().into_any_element())
    }
}

/// A disabled `Input` (`w-80`) showing a path the runtime chose.
fn read_only_field(value: &str, placeholder: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .w(px(320.))
        .h(px(32.))
        .px(px(11.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .opacity(0.64)
        .tw_sm()
        .text_color(if value.is_empty() { theme.muted_foreground.opacity(0.72) } else { theme.foreground })
        .child(div().min_w_0().truncate().child(if value.is_empty() {
            placeholder.to_owned()
        } else {
            value.to_owned()
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{settle_install, settle_page, setup_mode};
    use serde_json::json;

    #[test]
    fn setup_mode_defaults_to_the_existing_cli() {
        assert_eq!(setup_mode(Some(&json!({"setupMode": "managed"}))), "managed");
        assert_eq!(setup_mode(Some(&json!({}))), "existing");
        assert_eq!(setup_mode(None), "existing");
    }

    #[test]
    fn installs_settle_on_their_own_operation() {
        let started = json!({"phase": "downloading", "operationId": "a", "installedVersion": null});
        let other = json!({"phase": "succeeded", "operationId": "b", "installedVersion": "1.0.0"});
        assert_eq!(settle_install(&started, Some(&other)), None);
        let running = json!({"phase": "verifying", "operationId": "a", "installedVersion": null});
        assert_eq!(settle_install(&started, Some(&running)), None);
        let done = json!({"phase": "succeeded", "operationId": "a", "installedVersion": "1.0.0"});
        assert_eq!(settle_install(&started, Some(&done)), Some(true));
        let failed = json!({"phase": "failed", "operationId": "a", "installedVersion": null});
        assert_eq!(settle_install(&started, Some(&failed)), Some(false));
        let already = json!({"phase": "idle", "operationId": null, "installedVersion": "1.0.0"});
        assert_eq!(settle_install(&already, None), Some(true));
    }

    #[test]
    fn sign_in_pages_settle_per_flow() {
        let waiting = json!({"phase": "waiting", "flowId": "f", "authorizationUrl": "https://auth.example/a", "interaction": null});
        assert_eq!(settle_page(Some(&waiting), Some("f")), Some(Some("https://auth.example/a".into())));
        assert_eq!(settle_page(Some(&waiting), Some("other")), None);
        let starting = json!({"phase": "starting", "flowId": "f", "authorizationUrl": null});
        assert_eq!(settle_page(Some(&starting), Some("f")), None);
        let failed = json!({"phase": "failed", "flowId": "f", "authorizationUrl": null});
        assert_eq!(settle_page(Some(&failed), Some("f")), Some(None));
        let browser = json!({"phase": "waiting", "flowId": "f", "authorizationUrl": null,
            "interaction": {"type": "browser", "id": "i", "url": "https://auth.example/b", "requiresConsent": false}});
        assert_eq!(settle_page(Some(&browser), None), Some(Some("https://auth.example/b".into())));
    }
}
