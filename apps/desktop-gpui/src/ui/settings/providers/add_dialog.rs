//! `AddProviderInstanceDialog.tsx` with its wizard (`AddProviderInstanceWizardSteps.tsx`,
//! `ProviderWizardAuthenticationStep.tsx`, `AcpRegistrySearchStep.tsx`, `MultipleAccountsNote`,
//! `ChatGptConnectionButton`) on `ui/wizard.tsx`'s popup, panel and footer.
//!
//! The dialog is its own view so Settings and the Welcome page can both host it.

use super::accent::{self, AccentState};
use super::auth::AuthSection;
use super::codex::{AddCodexAccountDialog, CodexAccountEvent};
use super::drafts::Drafts;
use super::drivers::{self, DRIVERS, Driver};
use super::form::{self, FormHost, FormState};
use crate::i18n::t_jsx;
use super::jsx::rich_runs;
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::SettingsView;
use crate::ui::settings::kit;
use crate::ui::settings::panes::sm_button;
use crate::ui::tracked::tracked;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

const ACP: &str = "acpRegistry";
const SEARCH_MAX: usize = 120;
const SEARCH_LIMIT: u64 = 512;
const MULTIPLE_ACCOUNTS_FAQ_URL: &str = "https://github.com/pingdotgg/t3code/blob/main/docs/user/faq.md#can-i-add-a-bunch-of-accounts-for-one-provider";

const ADD_PROVIDER_STEPS: &[&str] = &["Provider", "Identity", "Config"];
const ACP_REGISTRY_STEPS: &[&str] = &["Provider", "Identity", "Sign in"];
const LOCAL_ACP_STEPS: &[&str] = &["Provider", "Identity"];

/// Settings' hosted dialog and its subscription.
#[derive(Default)]
pub struct AddState {
    dialog: Option<Entity<AddProviderDialog>>,
    _subscription: Option<Subscription>,
}

impl AddState {
    pub fn inputs(&self, cx: &App) -> Vec<Entity<InputState>> {
        self.dialog
            .as_ref()
            .map(|d| d.read(cx).inputs())
            .unwrap_or_default()
    }
}

/// Where Add provider opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AddStart {
    #[default]
    Drivers,
    /// "Show more" open, so the ACP Registry search is in view, as the Welcome page's Browse
    /// opens it (`showMoreProviders`).
    AcpRegistry,
}

/// What the dialog tells its host.
pub enum AddProviderEvent {
    Closed,
    /// The new instance's id; [`AddProviderDialog::driver`] names its driver.
    Created(String),
    /// "Continue with ChatGPT": the host swaps this dialog for Add ChatGPT account.
    ChatGptAccount,
}

/// `WizardNavigation`.
#[derive(Clone, Debug, PartialEq)]
enum Navigation {
    Navigate(usize),
    Blocked(usize),
}

/// `resolveWizardNavigation`.
fn resolve_navigation(
    current: usize,
    requested: usize,
    count: usize,
    instance_id_error: bool,
    identity_step: usize,
    prerequisite: Option<(usize, bool)>,
) -> Navigation {
    let last = count.saturating_sub(1);
    let target = requested.min(last);
    if let Some((step, true)) = prerequisite
        && current <= step
        && target > step
    {
        return Navigation::Blocked(step.min(last));
    }
    if current <= identity_step && target > identity_step && instance_id_error {
        return Navigation::Blocked(identity_step.min(last));
    }
    Navigation::Navigate(target)
}

/// `slugifyLabel`: at most 48 characters, so the composed id fits its 64-character cap.
fn slugify(label: &str) -> String {
    let lower = label.trim().to_lowercase();
    let mut slug = String::new();
    let mut gap = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap && !slug.is_empty() {
                slug.push('_');
            }
            gap = false;
            slug.push(c);
        } else {
            gap = true;
        }
    }
    slug.chars().take(48).collect()
}

/// `deriveInstanceId`.
fn derive_instance_id(driver: &str, label: &str) -> String {
    let slug = slugify(label);
    if slug.is_empty() {
        String::new()
    } else {
        format!("{driver}_{slug}")
    }
}

/// `deriveAvailableInstanceId`: the derived id, numbered past ones already taken.
fn derive_available(derive: impl Fn(&str) -> String, label: &str, existing: &HashSet<String>) -> String {
    let base = derive(label);
    if base.is_empty() || !existing.contains(&base) {
        return base;
    }
    let mut suffix = 2;
    loop {
        let text = format!("_{suffix}");
        let keep = 64usize.saturating_sub(text.len());
        let candidate = format!("{}{text}", base.chars().take(keep).collect::<String>());
        if !existing.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

/// `validateInstanceId`.
fn validate_instance_id(id: &str, existing: &HashSet<String>) -> Option<String> {
    if id.is_empty() {
        return Some(t("Instance ID is required."));
    }
    if id.len() > 64 {
        return Some(t("Instance ID must be 64 characters or fewer."));
    }
    let valid = id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Some(t("Instance ID must start with a letter and use only letters, digits, '-', or '_'."));
    }
    if existing.contains(id) {
        return Some(t_with("An instance named ''{id}'' already exists.", &[("id", id)]));
    }
    None
}

/// `isConfiguredAcpRegistryAgent`.
fn configured_registry_agent(instances: Option<&Value>, agent_id: &str) -> bool {
    instances
        .and_then(Value::as_object)
        .is_some_and(|instances| {
            instances.values().any(|instance| {
                str_field(instance, "driver") == Some(ACP)
                    && instance.get("config").is_some_and(|config| {
                        config.is_object()
                            && str_field(config, "source") != Some("local")
                            && str_field(config, "agentId") == Some(agent_id)
                    })
            })
        })
}

/// `resolveOfficialAcpRegistryIconUrl`: only the registry's own CDN.
fn official_icon_url(icon: Option<&str>) -> Option<String> {
    let url = url::Url::parse(icon?).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some("cdn.agentclientprotocol.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

#[derive(Clone, Default)]
struct Identity {
    label: String,
    accent: String,
    id_override: Option<String>,
}

/// `useAcpRegistrySearch`'s state.
#[derive(Default)]
struct Registry {
    text: String,
    submitted: String,
    debounce: Option<Task<()>>,
    results: Option<Vec<Value>>,
    error: Option<String>,
    /// The query in flight, and the one the results answer.
    pending: Option<String>,
    fetched: Option<String>,
    request: u64,
    preparing: Option<String>,
    prepare_error: Option<String>,
}

/// The Add provider dialog.
pub struct AddProviderDialog {
    stores: Stores,
    pub focus: FocusHandle,
    drafts: Drafts,
    form: FormState,
    accent: AccentState,
    step: usize,
    driver: String,
    identities: HashMap<String, Identity>,
    selected_acp: Option<Value>,
    local_environment: Vec<Value>,
    manual_acp: bool,
    show_more: bool,
    configs: HashMap<String, Value>,
    attempted: bool,
    saving: bool,
    created: Option<String>,
    label_input: Entity<InputState>,
    id_input: Entity<InputState>,
    id_placeholder: String,
    search_input: Entity<InputState>,
    registry: Registry,
    auth: Option<Entity<AuthSection>>,
    /// The `provider.auth.subscribe` stream the sign-in step reads.
    auth_stream: Option<String>,
    scroll: ScrollHandle,
    results_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AddProviderEvent> for AddProviderDialog {}

impl Drop for AddProviderDialog {
    fn drop(&mut self) {
        if let Some(key) = self.auth_stream.take() {
            self.stores.client.unsubscribe(key);
        }
    }
}

fn featured() -> impl Iterator<Item = &'static Driver> {
    DRIVERS.iter().filter(|d| d.kind != ACP && d.featured)
}

fn more() -> impl Iterator<Item = &'static Driver> {
    DRIVERS.iter().filter(|d| d.kind != ACP && !d.featured)
}

impl AddProviderDialog {
    pub fn new(start: AddStart, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let label_input = cx.new(|cx| InputState::new(window, cx).placeholder(t("e.g. Work")));
        let id_input = cx.new(|cx| InputState::new(window, cx));
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search agents…")));
        let subscriptions = vec![
            cx.subscribe_in(&label_input, window, |this, state, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => {
                        let label = state.read(cx).value().to_string();
                        this.identity_mut().label = label;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.identity_enter(window, cx),
                    _ => {}
                }
            }),
            cx.subscribe_in(&id_input, window, |this, state, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => {
                        let id = state.read(cx).value().to_string();
                        if id != this.instance_id(cx) {
                            this.identity_mut().id_override = Some(id);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.identity_enter(window, cx),
                    _ => {}
                }
            }),
            cx.subscribe_in(&search_input, window, |this, state, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => {
                        let text = state.read(cx).value().to_string();
                        if text.chars().count() > SEARCH_MAX {
                            let cut: String = text.chars().take(SEARCH_MAX).collect();
                            state.update(cx, |s, cx| s.set_value(cut, window, cx));
                            return;
                        }
                        this.type_query(text, cx);
                    }
                    InputEvent::PressEnter { .. } => this.submit_query(window, cx),
                    _ => {}
                }
            }),
        ];
        Self {
            stores: Stores::get(cx),
            drafts: Drafts::new(focus.clone()),
            focus,
            form: FormState::default(),
            accent: AccentState::default(),
            step: 0,
            driver: featured().next().map_or("codex", |d| d.kind).to_owned(),
            identities: HashMap::new(),
            selected_acp: None,
            local_environment: Vec::new(),
            manual_acp: false,
            show_more: start == AddStart::AcpRegistry,
            configs: HashMap::new(),
            attempted: false,
            saving: false,
            created: None,
            label_input,
            id_input,
            id_placeholder: String::new(),
            search_input,
            registry: Registry::default(),
            auth: None,
            auth_stream: None,
            scroll: ScrollHandle::new(),
            results_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The driver the dialog is adding, so a host can react to [`AddProviderEvent::Created`].
    pub fn driver(&self) -> &str {
        &self.driver
    }

    /// The dialog's text fields, so "/" types into them instead of jumping to search.
    pub fn inputs(&self) -> Vec<Entity<InputState>> {
        let mut inputs = vec![
            self.label_input.clone(),
            self.id_input.clone(),
            self.search_input.clone(),
        ];
        inputs.extend(self.drafts.inputs());
        inputs
    }

    fn definition(&self) -> &'static Driver {
        drivers::driver(&self.driver).unwrap_or(&DRIVERS[0])
    }

    fn is_acp(&self) -> bool {
        self.driver == ACP
    }

    fn default_identity(&self) -> Identity {
        Identity {
            label: self.definition().label.to_owned(),
            ..Default::default()
        }
    }

    fn identity(&self) -> Identity {
        self.identities
            .get(&self.driver)
            .cloned()
            .unwrap_or_else(|| self.default_identity())
    }

    fn identity_mut(&mut self) -> &mut Identity {
        let default = self.default_identity();
        self.identities
            .entry(self.driver.clone())
            .or_insert(default)
    }

    /// Codex and Claude's default ids are reserved: they run before they are configured.
    fn existing_ids(&self, cx: &App) -> HashSet<String> {
        let mut ids: HashSet<String> = ["codex", "claudeAgent"].map(str::to_owned).into();
        if let Some(instances) = self
            .stores
            .config
            .read(cx)
            .config
            .settings
            .get("providerInstances")
            .and_then(Value::as_object)
        {
            ids.extend(instances.keys().cloned());
        }
        ids
    }

    fn instance_id(&self, cx: &App) -> String {
        let identity = self.identity();
        if let Some(id) = identity.id_override {
            return id;
        }
        let (driver, label, acp) = (self.driver.clone(), self.definition().label, self.is_acp());
        derive_available(
            |candidate| {
                if candidate.trim().is_empty() || candidate == label {
                    if acp {
                        format!("{driver}_custom")
                    } else {
                        driver.clone()
                    }
                } else {
                    derive_instance_id(&driver, candidate)
                }
            },
            &identity.label,
            &self.existing_ids(cx),
        )
    }

    fn instance_id_error(&self, cx: &App) -> Option<String> {
        validate_instance_id(&self.instance_id(cx), &self.existing_ids(cx))
    }

    fn config_draft(&self) -> Value {
        self.configs
            .get(&self.driver)
            .cloned()
            .unwrap_or_else(|| json!({}))
    }

    fn is_local_acp(&self) -> bool {
        self.is_acp() && self.manual_acp && str_field(&self.config_draft(), "source") == Some("local")
    }

    fn acp_selection_error(&self) -> Option<String> {
        let config = self.config_draft();
        if self.is_local_acp() {
            let path = str_field(&config, "commandPath").map(str::trim).unwrap_or_default();
            return path.is_empty().then(|| t("Executable is required."));
        }
        let manual_agent = str_field(&config, "agentId").map(str::trim).unwrap_or_default();
        (self.selected_acp.is_none() && !(self.manual_acp && !manual_agent.is_empty()))
            .then(|| t("Select an ACP or configure one manually."))
    }

    fn steps(&self) -> &'static [&'static str] {
        if self.is_acp() {
            if self.is_local_acp() {
                LOCAL_ACP_STEPS
            } else {
                ACP_REGISTRY_STEPS
            }
        } else {
            ADD_PROVIDER_STEPS
        }
    }

    fn busy(&self) -> bool {
        self.saving || self.registry.preparing.is_some() || self.created.is_some()
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(AddProviderEvent::Closed);
    }

    /// `applyWizardNavigation`.
    fn apply_navigation(&mut self, navigation: Navigation, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let step = match navigation {
            Navigation::Blocked(step) => {
                self.attempted = true;
                step
            }
            Navigation::Navigate(step) => {
                if self.is_acp() && !self.is_local_acp() && step == 2 {
                    self.save(cx);
                    return;
                }
                step
            }
        };
        self.step = step;
        cx.notify();
    }

    /// `navigateToStep`, from the footer and Enter.
    fn navigate_to(&mut self, requested: usize, cx: &mut Context<Self>) {
        let id_error = self.instance_id_error(cx).is_some();
        let selection = self.acp_selection_error().is_some();
        let navigation = if self.is_acp() {
            resolve_navigation(
                self.step,
                requested,
                self.steps().len(),
                id_error,
                1,
                Some((0, selection)),
            )
        } else {
            resolve_navigation(self.step, requested, ADD_PROVIDER_STEPS.len(), id_error, 1, None)
        };
        self.apply_navigation(navigation, cx);
    }

    /// The step list's own navigation (`AddProviderInstanceWizardSteps`).
    fn step_clicked(&mut self, requested: usize, cx: &mut Context<Self>) {
        let id_error = self.instance_id_error(cx).is_some();
        let prerequisite = self
            .is_acp()
            .then(|| (0, self.acp_selection_error().is_some()));
        let navigation =
            resolve_navigation(self.step, requested, self.steps().len(), id_error, 1, prerequisite);
        self.apply_navigation(navigation, cx);
    }

    fn identity_enter(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_acp() {
            self.save(cx);
        } else {
            self.navigate_to(self.step + 1, cx);
        }
    }

    fn select_driver(&mut self, driver: &str, cx: &mut Context<Self>) {
        if self.registry.preparing.is_some() {
            return;
        }
        self.driver = driver.to_owned();
        self.manual_acp = false;
        self.attempted = false;
        cx.notify();
    }

    fn set_config_draft(&mut self, config: Option<Value>) {
        match config.filter(|c| c.as_object().is_some_and(|m| !m.is_empty())) {
            Some(config) => {
                self.configs.insert(self.driver.clone(), config);
            }
            None => {
                self.configs.remove(&self.driver);
            }
        }
    }

    /// `handleAcpPrepared`.
    fn acp_prepared(&mut self, agent: Value, cx: &mut Context<Self>) {
        self.driver = ACP.to_owned();
        let name = str_field(&agent, "name").unwrap_or_default().to_owned();
        let icon = official_icon_url(str_field(&agent, "icon"));
        let id = derive_available(
            |candidate| derive_instance_id(ACP, candidate),
            &name,
            &self.existing_ids(cx),
        );
        let identity = self.identities.entry(ACP.to_owned()).or_default();
        identity.label = name;
        identity.id_override = Some(id);
        let mut config = json!({
            "agentId": str_field(&agent, "id").unwrap_or_default(),
            "distribution": "auto",
        });
        if let Some(icon) = icon {
            config["registryIconUrl"] = json!(icon);
        }
        self.configs.insert(ACP.to_owned(), config);
        self.selected_acp = Some(agent);
        self.manual_acp = false;
        self.attempted = false;
        self.step = 1;
        cx.notify();
    }

    /// `handleManualAcpConfiguration`.
    fn manual_configuration(&mut self, cx: &mut Context<Self>) {
        self.driver = ACP.to_owned();
        self.selected_acp = None;
        self.manual_acp = true;
        self.configs.remove(ACP);
        let identity = self.identities.entry(ACP.to_owned()).or_default();
        identity.label = String::new();
        identity.id_override = None;
        self.attempted = false;
        cx.notify();
    }

    /// `handleLocalAcpConfiguration`.
    fn local_configuration(&mut self, cx: &mut Context<Self>) {
        self.driver = ACP.to_owned();
        self.selected_acp = None;
        self.manual_acp = true;
        self.configs
            .insert(ACP.to_owned(), json!({"source": "local", "commandArgs": []}));
        let identity = self.identities.entry(ACP.to_owned()).or_default();
        identity.label = t("Local ACP");
        identity.id_override = None;
        self.local_environment.clear();
        self.attempted = false;
        cx.notify();
    }

    /// `handleSave`.
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving || self.created.is_some() {
            return;
        }
        self.attempted = true;
        cx.notify();
        if self.instance_id_error(cx).is_some() || (self.is_acp() && self.acp_selection_error().is_some()) {
            return;
        }
        let mut config = self.config_draft();
        if self.driver == "codex" {
            config["setupMode"] = json!("existing");
        }
        let identity = self.identity();
        let mut instance = json!({"driver": self.driver, "enabled": true});
        let label = identity.label.trim();
        if !label.is_empty() {
            instance["displayName"] = json!(label);
        }
        if let Some(accent) = drivers::normalize_accent(Some(&identity.accent)) {
            instance["accentColor"] = json!(accent);
        }
        if config.as_object().is_some_and(|m| !m.is_empty()) {
            instance["config"] = config;
        }
        let local = self.is_local_acp();
        if local && !self.local_environment.is_empty() {
            instance["environment"] = Value::Array(self.local_environment.clone());
        }
        let instance_id = self.instance_id(cx);
        let registry = self.is_acp() && !local;
        let provider = self.definition().label;
        self.saving = true;
        let reply = self.stores.client.call_with_reply(
            "server.updateSettings",
            json!({
                "patch": {},
                "providerInstanceMutation": {"operation": "create", "instanceId": instance_id, "instance": instance},
            }),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(error)) = result {
                    this.saving = false;
                    this.stores.show_toast(
                        Toast::error(t("Could not add provider instance")).error_description(error),
                        cx,
                    );
                    cx.notify();
                    return;
                }
                cx.emit(AddProviderEvent::Created(instance_id.clone()));
                if registry {
                    this.saving = false;
                    this.step = 2;
                    this.start_sign_in(instance_id, cx);
                    cx.notify();
                    return;
                }
                this.stores.show_toast(
                    Toast::success(t("Provider instance added")).description(t_with(
                        "{provider} instance ''{instanceId}'' was added.",
                        &[("provider", provider), ("instanceId", &instance_id)],
                    )),
                    cx,
                );
                this.close(cx);
            });
        })
        .detach();
    }

    /// The registry agent's sign-in step: its auth state stream and `ProviderAuthenticationSection`.
    fn start_sign_in(&mut self, instance_id: String, cx: &mut Context<Self>) {
        let key = format!("add-provider-auth:{instance_id}");
        self.stores
            .client
            .subscribe(key.clone(), "provider.auth.subscribe", json!({"instanceId": instance_id}));
        self.auth_stream = Some(key);
        self.created = Some(instance_id);
        let _ = cx;
    }

    // `useAcpRegistrySearch`.

    fn type_query(&mut self, text: String, cx: &mut Context<Self>) {
        self.registry.prepare_error = None;
        self.registry.text = text;
        self.registry.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update(cx, |this, cx| {
                this.registry.submitted = this.registry.text.trim().to_owned();
                this.registry.debounce = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn submit_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = self.registry.text.trim().to_owned();
        self.registry.prepare_error = None;
        self.registry.debounce = None;
        if trimmed != self.registry.text {
            self.search_input
                .update(cx, |s, cx| s.set_value(trimmed.clone(), window, cx));
        }
        if trimmed == self.registry.submitted {
            self.registry.fetched = None;
        }
        self.registry.text = trimmed.clone();
        self.registry.submitted = trimmed;
        cx.notify();
    }

    fn clear_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.type_query(String::new(), cx);
    }

    /// Runs the search the submitted query asks for, once.
    fn ensure_search(&mut self, cx: &mut Context<Self>) {
        let query = self.registry.submitted.clone();
        if self.registry.fetched.as_ref() == Some(&query) || self.registry.pending.as_ref() == Some(&query) {
            return;
        }
        self.registry.request += 1;
        self.registry.pending = Some(query.clone());
        let request = self.registry.request;
        let input = if query.is_empty() {
            json!({"query": "", "limit": SEARCH_LIMIT})
        } else {
            json!({"query": query})
        };
        let reply = self.stores.client.call_with_reply("server.searchAcpRegistry", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.registry.request != request {
                    return;
                }
                this.registry.pending = None;
                this.registry.fetched = Some(query);
                match result {
                    Ok(Ok(value)) => {
                        this.registry.results = Some(
                            value
                                .get("agents")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default(),
                        );
                        this.registry.error = None;
                    }
                    Ok(Err(error)) => this.registry.error = Some(error),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prepare(&mut self, agent: Value, cx: &mut Context<Self>) {
        let Some(agent_id) = str_field(&agent, "id").map(str::to_owned) else {
            return;
        };
        self.registry.prepare_error = None;
        self.registry.preparing = Some(agent_id.clone());
        let reply = self
            .stores
            .client
            .call_with_reply("server.prepareAcpRegistryAgent", json!({"agentId": agent_id}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.registry.preparing = None;
                match result {
                    Ok(Ok(prepared)) => {
                        let mut agent = agent;
                        for key in ["agentId", "version", "distribution"] {
                            if let Some(value) = prepared.get(key) {
                                agent[if key == "agentId" { "id" } else { key }] = value.clone();
                            }
                        }
                        this.acp_prepared(agent, cx);
                    }
                    Ok(Err(error)) => {
                        let error = error.trim();
                        this.registry.prepare_error = Some(if error.is_empty() {
                            t("The ACP could not be prepared.")
                        } else {
                            error.to_owned()
                        });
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

/// The panel's fill and ring (`WizardPanel`).
fn panel(cx: &App) -> Div {
    let dark = cx.theme().is_dark();
    v_flex()
        .min_w_0()
        .px_6()
        .py_5()
        .border_y_1()
        .border_color(if dark { white().opacity(0.05) } else { black().opacity(0.05) })
        .bg(if dark {
            white().opacity(0.02)
        } else {
            cx.theme().background.opacity(0.8)
        })
}

/// `Badge variant="warning" size="sm"`.
fn warning_badge(text: &'static str, cx: &App) -> Div {
    let extra = crate::theme::extra(cx);
    let dark = cx.theme().is_dark();
    div()
        .flex_none()
        .h(px(16.))
        .min_w(px(16.))
        .px(px(3.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(extra.warning.opacity(if dark { 0.16 } else { 0.08 }))
        .text_size(px(10.))
        .line_height(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(extra.warning_foreground)
        .child(text)
}

/// `ChatGptConnectionButton`: the OpenAI mark and "Continue with ChatGPT".
fn chatgpt_button(id: &'static str, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    dialog::button_with(id, None, "", Variant::Primary, true, cx)
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
        .child(
            svg()
                .path("app-icons/OpenAI.svg")
                .size(px(16.))
                .flex_none()
                .text_color(theme.primary_foreground),
        )
        .child(tracked(t("Continue with ChatGPT"), 0.))
}

/// The ACP Registry logo as `AcpRegistryAgentIcon`'s fallback draws it.
fn registry_icon(size: f32, cx: &App) -> AnyElement {
    svg()
        .path("app-icons/ACPRegistryIcon.svg")
        .size(px(size))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
        .into_any_element()
}

impl AddProviderDialog {
    /// `WizardSteps`: a numbered list, done steps checked, the current one raised.
    fn render_steps(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let disabled = if self.is_acp() {
            self.busy()
        } else {
            self.saving || self.registry.preparing.is_some()
        };
        let ring = if dark { white().opacity(0.05) } else { black().opacity(0.05) };
        let card = crate::theme::extra(cx).card;
        h_flex()
            .gap_1()
            .rounded(px(12.))
            .bg(if dark { white().opacity(0.04) } else { theme.background })
            .border_1()
            .border_color(ring)
            .p(px(3.))
            .children(self.steps().iter().enumerate().map(|(index, step)| {
                let current = index == self.step;
                let done = index < self.step;
                let (fill, text, ring_color) = if done {
                    (theme.primary, theme.primary_foreground, theme.primary)
                } else if current {
                    (theme.primary.opacity(0.1), theme.primary, theme.primary.opacity(0.3))
                } else {
                    (
                        if dark { white().opacity(0.05) } else { card },
                        theme.muted_foreground,
                        if dark { white().opacity(0.1) } else { black().opacity(0.1) },
                    )
                };
                h_flex()
                    .id(SharedString::from(format!("add-provider-step-{index}")))
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if current { ring } else { transparent_black() })
                    .px(px(9.))
                    .py(px(7.))
                    .when(current, |d| d.bg(card).when(!dark, |d| d.shadow(kit::shadow_xs())))
                    .when(!disabled, |d| {
                        d.cursor_pointer()
                            .when(!current, |d| d.hover(move |s| s.bg(card)))
                            .on_click(cx.listener(move |this, _, _, cx| this.step_clicked(index, cx)))
                    })
                    .child(
                        div()
                            .size(px(22.))
                            .m(px(-1.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(ring_color)
                            .bg(fill)
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text)
                            .map(|d| {
                                if done {
                                    d.child(lucide(Lucide::Check).size(px(16.)))
                                } else {
                                    d.child((index + 1).to_string())
                                }
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if current {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            })
                            .child(t_ctx(step, "wizard step")),
                    )
            }))
            .into_any_element()
    }

    /// `ProviderOptionGrid`: two columns of radio cards.
    fn render_options(&self, options: Vec<&'static Driver>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let card = crate::theme::extra(cx).card;
        let disabled = self.registry.preparing.is_some();
        let rows = options.chunks(2).map(|pair| {
            let mut row = h_flex().gap_3().items_start();
            for option in pair {
                let checked = self.driver == option.kind;
                let base = if dark { white().opacity(0.03) } else { card };
                let hover = if dark { white().opacity(0.05) } else { theme.muted };
                let checked_bg = theme.primary.opacity(if dark { 0.15 } else { 0.08 });
                let kind = option.kind;
                row = row.child(
                    h_flex()
                        .id(SharedString::from(format!("add-provider-option-{kind}")))
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w_0()
                        .gap_3()
                        .rounded(px(8.))
                        .map(|d| {
                            if checked {
                                d.border_2().border_color(theme.primary).p(px(10.)).bg(checked_bg)
                            } else {
                                d.border_1()
                                    .border_color(if dark { white().opacity(0.05) } else { black().opacity(0.05) })
                                    .p(px(11.))
                                    .bg(base)
                                    .hover(move |s| s.bg(hover))
                            }
                        })
                        .text_color(if checked { theme.foreground } else { theme.muted_foreground })
                        .when(!disabled, |d| {
                            d.cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| this.select_driver(kind, cx)))
                        })
                        .child(
                            div()
                                .size(px(20.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(super::card::driver_logo(
                                    kind,
                                    option.label,
                                    if checked { theme.foreground } else { theme.muted_foreground },
                                    window,
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(option.label),
                        )
                        .when(checked, |d| {
                            d.child(
                                div()
                                    .size(px(20.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(theme.primary)
                                    .text_color(theme.primary_foreground)
                                    .child(lucide(Lucide::Check).size(px(14.))),
                            )
                        })
                        .children(option.badge.map(|badge| warning_badge(badge, cx))),
                );
            }
            if pair.len() == 1 {
                row = row.child(div().flex_1().flex_basis(px(0.)));
            }
            row
        });
        v_flex().gap_3().children(rows).into_any_element()
    }

    /// `MultipleAccountsNote`: Codex or Claude already has a signed-in account here.
    fn render_multiple_accounts(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = match self.driver.as_str() {
            "codex" => "Codex",
            "claudeAgent" => "Claude",
            _ => return None,
        };
        let signed_in = self.stores.config.read(cx).config.providers.iter().any(|p| {
            p.driver == self.driver
                && p.raw.pointer("/auth/status").and_then(Value::as_str) == Some("authenticated")
        });
        if !signed_in {
            return None;
        }
        let theme = cx.theme().clone();
        let info = crate::theme::extra(cx).info_foreground;
        let foreground = theme.foreground;
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .rounded(px(12.))
                .border_1()
                .border_color(info.opacity(0.32))
                .bg(info.opacity(0.04))
                .px(px(14.))
                .py_3()
                .tw_sm()
                .child(lucide(Lucide::Info).size(px(16.)).flex_none().text_color(info))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .text_color(theme.muted_foreground)
                        .children(
                            rich_runs("We do not recommend managing multiple {1} accounts in T3 Code. <a>More info</a>", &[name])
                                .into_iter()
                                .map(|(text, link)| {
                                    if link {
                                        div()
                                            .id("multiple-accounts-faq")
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

    /// `AcpRegistrySearchStep`.
    fn render_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let preparing = self.registry.preparing.clone();
        let busy = preparing.is_some();
        let frame = h_flex()
            .flex_1()
            .min_w(px(160.))
            .h(px(28.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(super::layout::control_bg(cx))
            .shadow(kit::shadow_xs())
            .when(busy, |d| d.opacity(0.64))
            .child(
                div().pl(px(9.)).flex_none().child(
                    lucide(Lucide::Search)
                        .size(px(16.))
                        .text_color(theme.muted_foreground.opacity(0.8)),
                ),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.search_input)
                        .appearance(false)
                        .disabled(busy)
                        .h(px(26.))
                        .pl(px(6.))
                        .pr(px(9.))
                        .py_0()
                        .text_size(px(14.)),
                ),
            );
        let search = crate::ui::widgets::input_focus_ring(
            frame,
            &self.search_input.read(cx).focus_handle(cx),
            cx,
        );
        let form_row = h_flex()
            .flex_wrap()
            .gap_2()
            .child(search)
            .child(
                sm_button("acp-enter-manually", t_jsx("Enter manually"), Variant::GhostMuted, !busy, cx)
                    .when(!busy, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| this.manual_configuration(cx)))
                    }),
            )
            .child(
                sm_button("acp-local-command", t_jsx("Local ACP command"), Variant::Outline, !busy, cx)
                    .when(!busy, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| this.local_configuration(cx)))
                    }),
            );
        let first_class: Vec<&str> = DRIVERS
            .iter()
            .flat_map(|d| d.acp_registry_agent_ids.iter().copied())
            .collect();
        let results: Option<Vec<Value>> = self.registry.results.as_ref().map(|agents| {
            agents
                .iter()
                .filter(|a| !first_class.contains(&str_field(a, "id").unwrap_or_default()))
                .cloned()
                .collect()
        });
        let initial = self.registry.pending.is_some() && results.is_none();
        let error = self
            .registry
            .prepare_error
            .clone()
            .or(self.registry.error.clone())
            .map(|error| {
                let danger = theme.danger;
                h_flex()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(danger.opacity(0.32))
                    .bg(danger.opacity(if theme.is_dark() { 0.12 } else { 0.06 }))
                    .px(px(14.))
                    .py_3()
                    .tw_sm()
                    .text_color(extra.error_foreground.opacity(0.8))
                    .child(error)
            });
        let instances = self
            .stores
            .config
            .read(cx)
            .config
            .settings
            .get("providerInstances")
            .cloned();
        let list = results.map(|agents| -> AnyElement {
            if agents.is_empty() {
                return v_flex()
                    .min_h(px(112.))
                    .items_center()
                    .justify_center()
                    .rounded(px(16.))
                    .border_1()
                    .border_dashed()
                    .border_color(theme.border)
                    .px_4()
                    .child(
                        div()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t_jsx("No compatible agents found")),
                    )
                    .child(
                        div()
                            .mt_1()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(t_jsx("Try a broader search.")),
                    )
                    .into_any_element();
            }
            let rows = agents.into_iter().map(|agent| {
                let id = str_field(&agent, "id").unwrap_or_default().to_owned();
                let name = str_field(&agent, "name").unwrap_or_default().to_owned();
                let description = str_field(&agent, "description")
                    .filter(|d| !d.is_empty())
                    .map(str::to_owned);
                let about = str_field(&agent, "website")
                    .filter(|u| !u.is_empty())
                    .or(str_field(&agent, "repository").filter(|u| !u.is_empty()))
                    .map(str::to_owned);
                let added = configured_registry_agent(instances.as_ref(), &id);
                let is_preparing = preparing.as_deref() == Some(id.as_str());
                let can_add = preparing.is_none() && !added;
                let label = if added {
                    t("Added")
                } else if is_preparing {
                    if str_field(&agent, "distribution") == Some("binary") {
                        t("Downloading")
                    } else {
                        t("Preparing")
                    }
                } else {
                    t_ctx("Add", "verb, adds an agent")
                };
                let add = if is_preparing {
                    let (fill, text) = (theme.secondary, theme.secondary_foreground);
                    h_flex()
                        .id(SharedString::from(format!("acp-add-{id}")))
                        .flex_none()
                        .h(px(24.))
                        .px(px(7.))
                        .rounded(px(8.))
                        .bg(fill)
                        .opacity(0.64)
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text)
                        .child(label)
                } else {
                    kit::outline_button_xs(
                        SharedString::from(format!("acp-add-{id}")),
                        None,
                        label,
                        can_add,
                        cx,
                    )
                    .when(can_add, |b| {
                        let agent = agent.clone();
                        b.on_click(cx.listener(move |this, _, _, cx| this.prepare(agent.clone(), cx)))
                    })
                };
                v_flex().min_w_0().py(px(10.)).child(
                    h_flex()
                        .min_w_0()
                        .justify_between()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_3()
                                .child(registry_icon(24., cx))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .tw_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.foreground)
                                                .child(name.clone()),
                                        )
                                        .children(description.map(|d| {
                                            div()
                                                .mt_0p5()
                                                .truncate()
                                                .tw_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(d)
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .gap(px(6.))
                                .children(about.map(|url| {
                                    kit::ghost_icon_button(
                                        SharedString::from(format!("acp-about-{id}")),
                                        Lucide::ExternalLink,
                                        24.,
                                        14.,
                                        cx,
                                    )
                                    .tooltip(tip(t_text("About {1}", &[&name], None)))
                                    .on_click(move |_, _, cx| cx.open_url(&url))
                                }))
                                .child(add),
                        ),
                )
            });
            div()
                .relative()
                .max_h(px(256.))
                .child(
                    v_flex()
                        .id("acp-registry-results")
                        .max_h(px(256.))
                        .overflow_y_scroll()
                        .track_scroll(&self.results_scroll)
                        .pr(px(10.))
                        .children(rows),
                )
                .child(crate::ui::widgets::scrollbar(
                    "acp-registry-results-scrollbar",
                    &self.results_scroll,
                    cx,
                ))
                .into_any_element()
        });
        let _ = window;
        v_flex()
            .gap_3()
            .child(form_row)
            .children(error)
            .when(initial, |d| {
                d.child(
                    h_flex()
                        .min_h(px(80.))
                        .justify_center()
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Searching the registry...")),
                )
            })
            .children(list)
            .into_any_element()
    }

    /// "Enter manually" or "Local ACP command": the registry driver's form, and a local
    /// command's variables.
    fn render_manual(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let local = self.is_local_acp();
        let label = self.stores.config.read(cx).config.environment_label();
        let host = FormHost {
            view: cx.entity().downgrade(),
            state: |this: &mut AddProviderDialog| &mut this.form,
        };
        let view = cx.entity().downgrade();
        let config = self.config_draft();
        let stores = self.stores.clone();
        let mut rows = form::settings_form(
            &host,
            &mut self.drafts,
            &mut self.form,
            &stores,
            "add-provider-acpRegistry-manual",
            drivers::driver(ACP).unwrap_or(&DRIVERS[0]),
            Some(&config),
            Rc::new(move |next, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.set_config_draft(next);
                    cx.notify();
                });
            }),
            window,
            cx,
        );
        if local {
            let view = cx.entity().downgrade();
            let environment = self.local_environment.clone();
            rows.push(form::env_section(
                &host,
                &mut self.drafts,
                &mut self.form,
                &stores,
                "add-provider-local-acp",
                &environment,
                Rc::new(move |env, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.local_environment = env;
                        cx.notify();
                    });
                }),
                window,
                cx,
            ));
        }
        let error = (self.attempted && self.acp_selection_error().is_some())
            .then(|| self.acp_selection_error())
            .flatten()
            .map(|e| div().tw_2xs().text_color(theme.danger).child(e));
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .items_start()
                    .justify_between()
                    .gap_3()
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(if local { t("Local ACP command") } else { t("Enter manually") }),
                            )
                            .child(div().mt_0p5().tw_xs().text_color(theme.muted_foreground).child(
                                if local {
                                    t_with("Run an installed ACP executable on {environment}.", &[("environment", &label)])
                                } else {
                                    t("Enter an official registry ID and any local executable or auth override.")
                                },
                            )),
                    )
                    .child(
                        crate::ui::settings::panes::xs_button(
                            "acp-search-registry",
                            None,
                            t_jsx("Search registry"),
                            Variant::Ghost,
                            true,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.manual_acp = false;
                            this.attempted = false;
                            cx.notify();
                        })),
                    ),
            )
            .child(v_flex().gap_1().children(rows))
            .children(error)
            .into_any_element()
    }

    /// Step 0: the drivers, the note, and "Show more" with the ACP Registry.
    fn render_provider_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let mut out = vec![
            v_flex()
                .gap_2()
                .child(
                    div()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(t_ctx("Provider", "wizard step")),
                )
                .child(self.render_options(featured().collect(), window, cx))
                .children(self.render_multiple_accounts(cx))
                .into_any_element(),
        ];
        let open = self.show_more;
        let toggle = crate::ui::settings::panes::xs_button(
            "add-provider-show-more",
            None,
            if open { t("Show less") } else { t("Show more") },
            Variant::GhostMuted,
            true,
            cx,
        )
        .child(
            lucide(if open { Lucide::ChevronUp } else { Lucide::ChevronDown })
                .size(px(14.))
                .mx(px(-2.)),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.show_more = !this.show_more;
            cx.notify();
        }));
        let mut fold = v_flex().child(h_flex().pt_2().child(toggle));
        if open {
            let divider = |cx: &App| div().flex_1().border_t_1().border_color(cx.theme().border.opacity(0.7));
            let acp = if self.is_acp() && self.manual_acp {
                self.render_manual(window, cx)
            } else {
                let error = (self.is_acp() && self.attempted)
                    .then(|| self.acp_selection_error())
                    .flatten()
                    .map(|e| div().mt_2().tw_2xs().text_color(theme.danger).child(e));
                v_flex()
                    .child(self.render_search(window, cx))
                    .children(error)
                    .into_any_element()
            };
            fold = fold.child(
                v_flex()
                    .gap_4()
                    .pt_4()
                    .child(self.render_options(more().collect(), window, cx))
                    .child(
                        h_flex()
                            .gap_3()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(divider(cx))
                            .child(t_jsx("Or choose from ACP Registry"))
                            .child(divider(cx)),
                    )
                    .child(acp),
            );
        }
        out.push(fold.into_any_element());
        out
    }

    /// Step 1: the label, the instance id and the accent color.
    fn render_identity_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let mut out = Vec::new();
        if self.is_acp()
            && let Some(agent) = self.selected_acp.clone()
        {
            let link = |id: &'static str, label: String, url: Option<String>, cx: &App| {
                let foreground = cx.theme().foreground;
                url.filter(|u| !u.is_empty()).map(|url| {
                    div()
                        .id(id)
                        .cursor_pointer()
                        .text_color(cx.theme().muted_foreground)
                        .hover(move |s| s.text_color(foreground))
                        .child(label)
                        .on_click(move |_, _, cx| cx.open_url(&url))
                })
            };
            out.push(
                h_flex()
                    .mb_4()
                    .items_start()
                    .justify_between()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.border.opacity(0.7))
                    .pb_3()
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(str_field(&agent, "name").unwrap_or_default().to_owned()),
                            )
                            .child(div().mt_0p5().tw_xs().text_color(theme.muted_foreground).child(format!(
                                "v{} · {}",
                                str_field(&agent, "version").unwrap_or_default(),
                                str_field(&agent, "distribution").unwrap_or_default()
                            ))),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .tw_2xs()
                            .children(link("acp-docs", t_jsx("Docs"), str_field(&agent, "website").map(str::to_owned), cx))
                            .children(link(
                                "acp-source",
                                t_ctx("Source", "link to source code"),
                                str_field(&agent, "repository").map(str::to_owned),
                                cx,
                            )),
                    )
                    .into_any_element(),
            );
        }
        let identity = self.identity();
        let instance_id = self.instance_id(cx);
        let id_error = self.instance_id_error(cx);
        let show_error = self.attempted && id_error.is_some();
        for (input, value) in [(&self.label_input, identity.label.clone()), (&self.id_input, instance_id.clone())] {
            if !input.read(cx).focus_handle(cx).is_focused(window) && input.read(cx).value().as_ref() != value {
                input.update(cx, |s, cx| s.set_value(value, window, cx));
            }
        }
        let id_placeholder = format!("{}_work", self.driver);
        if self.id_placeholder != id_placeholder {
            self.id_placeholder = id_placeholder.clone();
            self.id_input
                .update(cx, |s, cx| s.set_placeholder(id_placeholder, window, cx));
        }
        let view = cx.entity().downgrade();
        let display = if identity.label.is_empty() {
            self.definition().label.to_owned()
        } else {
            identity.label.clone()
        };
        let picker = accent::accent_picker(
            &mut self.accent,
            &format!("add-provider-{}", self.driver),
            &display,
            &identity.accent,
            Rc::new(move |color, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.identity_mut().accent = color;
                    cx.notify();
                });
            }),
            window,
            cx,
        );
        let field = |input: &Entity<InputState>, invalid: bool, cx: &App| {
            h_flex().w(px(224.)).child(form::sm_input(input, false, invalid, cx))
        };
        let mut id_row = kit::row("add-provider-instance-id", t_jsx("Instance ID"))
            .desc(t_jsx("Letters, digits, '-', or '_'."))
            .control(field(&self.id_input, show_error, cx));
        if show_error && let Some(error) = id_error {
            id_row = id_row.status(div().text_color(theme.danger).child(error));
        }
        out.push(
            v_flex()
                .gap_1()
                .child(
                    kit::row("add-provider-label", t_ctx("Label", "noun, display name"))
                        .desc(t_jsx("Shown in the provider list."))
                        .control(field(&self.label_input, false, cx)),
                )
                .child(id_row)
                .child(
                    kit::row("add-provider-accent", t("Accent color"))
                        .desc(t("Optional marker shown in the picker."))
                        .control(picker),
                )
                .into_any_element(),
        );
        out
    }

    /// Step 2 for drivers other than the registry: the driver's settings form.
    fn render_config_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let definition = self.definition();
        if drivers::fields(definition, None).is_empty() {
            return vec![
                div()
                    .tw_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t_jsx("This driver has no required configuration. You can add the instance now."))
                    .into_any_element(),
            ];
        }
        let host = FormHost {
            view: cx.entity().downgrade(),
            state: |this: &mut AddProviderDialog| &mut this.form,
        };
        let view = cx.entity().downgrade();
        let config = self.config_draft();
        let stores = self.stores.clone();
        let rows = form::settings_form(
            &host,
            &mut self.drafts,
            &mut self.form,
            &stores,
            &format!("add-provider-{}", self.driver),
            definition,
            Some(&config),
            Rc::new(move |next, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.set_config_draft(next);
                    cx.notify();
                });
            }),
            window,
            cx,
        );
        vec![v_flex().gap_1().children(rows).into_any_element()]
    }

    /// `ProviderWizardAuthenticationStep`: the registry agent's sign-in, or why there is none.
    fn render_sign_in(&mut self, instance_id: &str, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let provider = self
            .stores
            .config
            .read(cx)
            .config
            .provider(instance_id)
            .map(|p| p.raw.clone());
        let auth = self
            .auth_stream
            .as_ref()
            .and_then(|key| self.stores.streams.read(cx).items.get(key).cloned());
        let phase = auth.as_ref().and_then(|a| str_field(a, "phase"));
        let active = matches!(phase, Some("starting" | "waiting" | "verifying"));
        let status = provider
            .as_ref()
            .and_then(|p| p.pointer("/auth/status"))
            .and_then(Value::as_str);
        let signed_in = status == Some("authenticated") || (status == Some("unknown") && phase == Some("succeeded"));
        let methods = auth.as_ref().and_then(|a| a.get("methods")).and_then(Value::as_array);
        let discovering = !signed_in && methods.is_none();
        let can_authenticate = methods.is_some_and(|m| !m.is_empty());
        let body: AnyElement = if provider.is_some() && (can_authenticate || signed_in) {
            let section = self
                .auth
                .get_or_insert_with(|| {
                    let id = instance_id.to_owned();
                    cx.new(|cx| AuthSection::new(id, true, window, cx))
                })
                .clone();
            div().child(section).into_any_element()
        } else {
            let docs = provider
                .as_ref()
                .and_then(|p| p.pointer("/setup/documentationUrl"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let description = if discovering {
                t("Discovering sign-in methods…")
            } else {
                auth.as_ref()
                    .and_then(|a| str_field(a, "message"))
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        t("No in-app sign-in advertised. Follow the provider's docs to finish setup.")
                    })
            };
            let mut row = kit::row("add-provider-account", t("Account")).desc(description);
            if discovering {
                row = row.control(sm_button("add-provider-sign-in", t_jsx("Sign in"), Variant::Outline, false, cx));
            } else if let Some(url) = docs {
                row = row.control(
                    sm_button("add-provider-docs", t_jsx("Open docs"), Variant::Outline, true, cx)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
            row.into_any_element()
        };
        let finish = sm_button(
            "add-provider-finish",
            if signed_in { t("Done") } else { t("Skip for now") },
            if signed_in { Variant::Primary } else { Variant::Outline },
            !active,
            cx,
        )
        .when(!active, |b| b.on_click(cx.listener(|this, _, _, cx| this.close(cx))));
        (
            panel(cx).min_h(px(288.)).child(v_flex().gap_1().child(body)).into_any_element(),
            h_flex()
                .justify_end()
                .gap_2()
                .px_6()
                .py_4()
                .child(finish)
                .into_any_element(),
        )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.saving || self.registry.preparing.is_some();
        let back = sm_button(
            "add-provider-back",
            if self.step == 0 { t("Cancel") } else { t("Back") },
            if self.step == 0 { Variant::GhostMuted } else { Variant::Outline },
            !busy,
            cx,
        )
        .when(!busy, |b| {
            b.on_click(cx.listener(|this, _, _, cx| {
                if this.step == 0 {
                    this.close(cx);
                } else {
                    this.step -= 1;
                    cx.notify();
                }
            }))
        });
        let acp = self.is_acp();
        let mut footer = h_flex().justify_end().gap_2().px_6().py_4().child(back);
        if self.step == 0 && self.driver == "codex" {
            footer = footer
                .child(
                    sm_button("add-provider-manual", t_jsx("Configure manually"), Variant::Outline, true, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.navigate_to(1, cx))),
                )
                .child(
                    chatgpt_button("add-provider-chatgpt", cx)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(AddProviderEvent::ChatGptAccount))),
                );
        } else if self.step < if acp { 1 } else { 2 } {
            let preparing = self.registry.preparing.is_some();
            footer = footer.child(
                sm_button("add-provider-next", t_jsx("Next"), Variant::Primary, !preparing, cx).when(!preparing, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.navigate_to(this.step + 1, cx)))
                }),
            );
        } else {
            let label = if self.saving {
                t("Adding...")
            } else if acp && !self.is_local_acp() {
                t("Continue to sign-in")
            } else {
                t("Add instance")
            };
            footer = footer.child(
                sm_button("add-provider-save", label, Variant::Primary, !self.saving, cx)
                    .when(!self.saving, |b| b.on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
            );
        }
        footer.into_any_element()
    }
}

impl Render for AddProviderDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        self.drafts.mark();
        let show_search =
            self.created.is_none() && self.step == 0 && !(self.is_acp() && self.manual_acp);
        if show_search {
            self.ensure_search(cx);
        }
        let label = self.stores.config.read(cx).config.environment_label();
        let header = v_flex()
            .gap_2()
            .px_6()
            .pt_6()
            .pb_3()
            .child(
                div()
                    .tw(20., 27.5)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("Add provider")),
            )
            .child(
                div()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(t_text("Add an account or configure a provider on {1}.", &[&label], None)),
            )
            .child(self.render_steps(cx));
        let (body, footer) = match self.created.clone() {
            Some(instance_id) => self.render_sign_in(&instance_id, window, cx),
            None => {
                let children = match self.step {
                    0 => self.render_provider_step(window, cx),
                    1 => self.render_identity_step(window, cx),
                    _ if !self.is_acp() => self.render_config_step(window, cx),
                    _ => Vec::new(),
                };
                let tall = self.is_acp() && self.step == 1;
                (
                    panel(cx)
                        .when(tall, |d| d.min_h(px(288.)))
                        .children(children)
                        .into_any_element(),
                    self.render_footer(cx),
                )
            }
        };
        self.drafts.sweep();
        let popup = dialog::popup("add-provider-popup", 768., cx)
            .child(
                div()
                    .id("add-provider-scroll")
                    .flex_shrink(1.)
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(v_flex().child(header).child(body).child(footer)),
            )
            .child(crate::ui::widgets::scrollbar(
                "add-provider-scrollbar",
                &self.scroll,
                cx,
            ))
            .child(
                dialog::close_button("add-provider-close", cx)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        dialog::overlay("add-provider-dialog", cx)
            .track_focus(&self.focus)
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                let searching = this.search_input.read(cx).focus_handle(cx).is_focused(window);
                if searching && !this.registry.text.is_empty() {
                    this.clear_query(window, cx);
                } else {
                    this.close(cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(popup)
    }
}

/// Add provider, and the Add ChatGPT account dialog it hands over to, hosted by a page outside
/// Settings (the Welcome page).
#[derive(Default)]
pub struct DialogHost {
    add: Option<(Entity<AddProviderDialog>, Subscription)>,
    codex: Option<(Entity<AddCodexAccountDialog>, Subscription)>,
    /// What had focus before the dialog opened.
    focus: Option<FocusHandle>,
}

/// Where a host keeps its [`DialogHost`], and what it does once an instance is added
/// (`onCreated(instanceId, driver)`).
pub struct HostHooks<T: 'static> {
    pub host: fn(&mut T) -> &mut DialogHost,
    pub created: fn(&mut T, &str, &str, &mut Context<T>),
}

impl<T: 'static> Clone for HostHooks<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for HostHooks<T> {}

impl DialogHost {
    /// The open dialog, over the host's content.
    pub fn element(&self) -> Option<AnyElement> {
        self.codex
            .as_ref()
            .map(|(d, _)| d.clone().into_any_element())
            .or_else(|| self.add.as_ref().map(|(d, _)| d.clone().into_any_element()))
    }

    pub fn open_add<T: 'static>(
        this: &mut T,
        hooks: HostHooks<T>,
        start: AddStart,
        restore: FocusHandle,
        window: &mut Window,
        cx: &mut Context<T>,
    ) {
        let dialog = cx.new(|cx| AddProviderDialog::new(start, window, cx));
        let subscription = cx.subscribe_in(&dialog, window, move |this, dialog, event: &AddProviderEvent, window, cx| {
            match event {
                AddProviderEvent::Closed => Self::close(this, hooks, window, cx),
                AddProviderEvent::Created(id) => {
                    let driver = dialog.read(cx).driver().to_owned();
                    (hooks.created)(this, &driver, id, cx);
                }
                AddProviderEvent::ChatGptAccount => {
                    (hooks.host)(this).add = None;
                    Self::open_codex(this, hooks, window, cx);
                }
            }
        });
        let focus = dialog.read(cx).focus.clone();
        focus.focus(window, cx);
        let host = (hooks.host)(this);
        host.add = Some((dialog, subscription));
        host.focus = Some(restore);
        cx.notify();
    }

    /// `AddManagedCodexAccountDialog`, as Add provider's "Continue with ChatGPT" opens it.
    pub fn open_codex<T: 'static>(this: &mut T, hooks: HostHooks<T>, window: &mut Window, cx: &mut Context<T>) {
        let dialog = cx.new(|cx| AddCodexAccountDialog::new(window, cx));
        let subscription = cx.subscribe_in(&dialog, window, move |this, _, event: &CodexAccountEvent, window, cx| {
            match event {
                CodexAccountEvent::Closed => Self::close(this, hooks, window, cx),
                CodexAccountEvent::Created(id) => (hooks.created)(this, "codex", id, cx),
            }
        });
        (hooks.host)(this).codex = Some((dialog, subscription));
        cx.notify();
    }

    fn close<T: 'static>(this: &mut T, hooks: HostHooks<T>, window: &mut Window, cx: &mut Context<T>) {
        let host = (hooks.host)(this);
        host.add = None;
        host.codex = None;
        if let Some(focus) = host.focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }
}

impl SettingsView {
    pub(crate) fn open_add_provider_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| AddProviderDialog::new(AddStart::Drivers, window, cx));
        let subscription = cx.subscribe_in(&dialog, window, |this, _, event: &AddProviderEvent, window, cx| {
            match event {
                AddProviderEvent::Closed => this.close_add_provider_dialog(window, cx),
                AddProviderEvent::Created(id) => {
                    this.providers.selected = Some(id.clone());
                    cx.notify();
                }
                AddProviderEvent::ChatGptAccount => {
                    this.close_add_provider_dialog(window, cx);
                    this.open_codex_account_dialog(window, cx);
                }
            }
        });
        let focus = dialog.read(cx).focus.clone();
        focus.focus(window, cx);
        self.providers.add = AddState {
            dialog: Some(dialog),
            _subscription: Some(subscription),
        };
        cx.notify();
    }

    fn close_add_provider_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.providers.add = AddState::default();
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn render_add_provider_dialog(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.providers
            .add
            .dialog
            .clone()
            .map(|dialog| dialog.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Navigation, configured_registry_agent, derive_available, derive_instance_id, official_icon_url,
        resolve_navigation, validate_instance_id,
    };
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn navigation_follows_the_wizard_logic() {
        assert_eq!(resolve_navigation(0, 2, 3, false, 1, None), Navigation::Navigate(2));
        assert_eq!(resolve_navigation(0, 2, 3, true, 1, None), Navigation::Blocked(1));
        assert_eq!(resolve_navigation(1, 0, 3, true, 1, None), Navigation::Navigate(0));
        assert_eq!(resolve_navigation(0, 1, 3, false, 1, Some((0, true))), Navigation::Blocked(0));
        assert_eq!(resolve_navigation(0, 9, 2, false, 1, Some((0, false))), Navigation::Navigate(1));
    }

    #[test]
    fn instance_ids_derive_from_labels() {
        let existing: HashSet<String> = ["codex", "codex_work"].map(str::to_owned).into();
        assert_eq!(derive_instance_id("codex", "  Work Account! "), "codex_work_account");
        assert_eq!(derive_instance_id("codex", "!!!"), "");
        assert_eq!(
            derive_available(|l| derive_instance_id("codex", l), "Work", &existing),
            "codex_work_2"
        );
        assert_eq!(validate_instance_id("codex", &existing).as_deref(), Some("An instance named 'codex' already exists."));
        assert!(validate_instance_id("1abc", &existing).is_some());
        assert_eq!(validate_instance_id("abc-1_x", &existing), None);
    }

    #[test]
    fn registry_agents_and_icons() {
        let instances = json!({
            "a": {"driver": "acpRegistry", "config": {"agentId": "devin"}},
            "b": {"driver": "acpRegistry", "config": {"source": "local", "agentId": "local"}},
        });
        assert!(configured_registry_agent(Some(&instances), "devin"));
        assert!(!configured_registry_agent(Some(&instances), "local"));
        assert_eq!(
            official_icon_url(Some("https://cdn.agentclientprotocol.com/registry/v1/latest/devin.svg")).as_deref(),
            Some("https://cdn.agentclientprotocol.com/registry/v1/latest/devin.svg")
        );
        assert_eq!(official_icon_url(Some("https://evil.example/x.svg")), None);
    }
}
