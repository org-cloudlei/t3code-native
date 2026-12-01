//! The Welcome page's rules (`apps/web/src/onboarding/*.logic.ts`): which agents are ready and
//! what each row offers, the projects found in agent history and how they group, and the
//! first-run gate that decides when the page opens by itself.

use super::config::Provider;
use crate::i18n::{number, t, t_ctx, t_with};
use super::shell::{Project, ThreadShell};
use super::str_field;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

/// `welcomeAgentState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    Ready,
    SignIn,
    Attention,
    Disabled,
    Install,
    Checking,
}

fn auth_status(provider: &Provider) -> Option<&str> {
    provider.raw.pointer("/auth/status").and_then(Value::as_str)
}

fn compatibility_broken(provider: &Provider) -> bool {
    provider.raw.pointer("/compatibilityAdvisory/status").and_then(Value::as_str) == Some("broken")
}

/// `getOnboardingProviderState`.
pub fn onboarding_state(provider: &Provider) -> AgentState {
    if !provider.enabled || provider.status == "disabled" {
        return AgentState::Disabled;
    }
    let auth = auth_status(provider).unwrap_or("unknown");
    if !provider.installed && provider.status == "warning" && auth == "unknown" {
        return AgentState::Checking;
    }
    if !provider.installed {
        return AgentState::Install;
    }
    if auth == "unauthenticated" {
        return AgentState::SignIn;
    }
    if provider.status == "ready" {
        return AgentState::Ready;
    }
    AgentState::Attention
}

/// `providerInstanceConfigEnabledFlag`.
fn config_enabled_flag(config: Option<&Value>) -> Option<bool> {
    config?.as_object()?.get("enabled")?.as_bool()
}

/// `DEFAULT_DISABLED_PROVIDER_DRIVERS`: must match each driver's enabled decoding default.
const DEFAULT_DISABLED_DRIVERS: [&str; 8] =
    ["cursor", "grok", "fx", "kiro", "muse", "pi", "opencode", "antigravity"];

/// `resolveProjectProviderInstanceEnabled(settings, null, instanceId)`.
pub fn instance_enabled(settings: &Value, instance_id: &str) -> bool {
    let Some(instance) = settings.pointer("/providerInstances").and_then(|m| m.get(instance_id)) else {
        return matches!(instance_id, "codex" | "claudeAgent");
    };
    let config_enabled = config_enabled_flag(instance.get("config"));
    let enabled = instance.get("enabled").and_then(Value::as_bool);
    if enabled == Some(false) || config_enabled == Some(false) {
        return false;
    }
    enabled.or(config_enabled).unwrap_or_else(|| {
        let driver = str_field(instance, "driver").unwrap_or("");
        !DEFAULT_DISABLED_DRIVERS.contains(&driver)
    })
}

/// `welcomeAgentState`: an agent's state for new threads on this computer. `settings` is
/// `Value::Null` until the server config arrives.
pub fn agent_state(provider: &Provider, settings: &Value) -> AgentState {
    if !provider.is_available {
        return AgentState::Attention;
    }
    if settings.is_object() && !instance_enabled(settings, &provider.instance_id) {
        return AgentState::Disabled;
    }
    let state = onboarding_state(provider);
    if state == AgentState::Ready && compatibility_broken(provider) {
        return AgentState::Attention;
    }
    // An ACP agent that is not prepared reports the same fields as one still being checked.
    if state == AgentState::Checking && provider.driver == "acpRegistry" {
        return AgentState::Attention;
    }
    state
}

/// `isManagedDriverAllowed` against the server's `managedPolicy`.
pub fn driver_allowed(config: &Value, driver: &str) -> bool {
    match config.pointer("/managedPolicy/limits/providers/allowedDrivers").and_then(Value::as_array) {
        Some(allowed) => allowed.iter().any(|d| d.as_str() == Some(driver)),
        None => true,
    }
}

fn humanize_slug(slug: &str) -> String {
    let mut spaced = String::new();
    let mut previous: Option<char> = None;
    for c in slug.chars() {
        if c.is_ascii_uppercase() && previous.is_some_and(|p| p.is_ascii_lowercase()) {
            spaced.push(' ');
        }
        spaced.push(if c == '_' || c == '-' { ' ' } else { c });
        previous = Some(c);
    }
    let collapsed = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    let mut at_word = true;
    for c in collapsed.chars() {
        if at_word && c.is_alphanumeric() {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        at_word = !(c.is_alphanumeric() || c == '_');
    }
    out
}

/// `PROVIDER_DISPLAY_NAMES`.
fn kind_label(driver: &str) -> Option<&'static str> {
    Some(match driver {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claudeAgent" => "Claude",
        "cursor" => "Cursor",
        "grok" => "Grok",
        "fx" => "fx",
        "kiro" => "Kiro",
        "muse" => "Muse Code",
        "acpRegistry" => "ACP Registry",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        _ => return None,
    })
}

/// `resolveProviderInstanceDisplayName`.
pub fn agent_name(provider: &Provider) -> String {
    let snapshot = str_field(&provider.raw, "displayName").map(str::trim).filter(|n| !n.is_empty());
    let kind = kind_label(&provider.driver)
        .map(str::to_owned)
        .unwrap_or_else(|| humanize_slug(&provider.driver));
    if let Some(name) = snapshot
        && name != kind
    {
        return name.to_owned();
    }
    if provider.instance_id != provider.driver {
        let humanized = humanize_slug(&provider.instance_id);
        if !humanized.is_empty() {
            return humanized;
        }
    }
    snapshot.map(str::to_owned).unwrap_or(kind)
}

/// `groupWelcomeAgents`: agents already on this computer and agents the user can add.
#[derive(Default)]
pub struct Agents {
    pub checking: bool,
    pub ready_count: usize,
    pub found: Vec<Provider>,
    pub available: Vec<Provider>,
}

/// Ready agents first, then ones that need a sign-in or a look. Never ranked by vendor.
fn found_order(state: AgentState) -> Option<u8> {
    match state {
        AgentState::Ready => Some(0),
        AgentState::SignIn => Some(1),
        AgentState::Attention => Some(2),
        _ => None,
    }
}

/// `localeCompare` for agent names: case-insensitive first, so "fx" sorts among the F's.
fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

/// `providers` is `None` until the server config arrives.
pub fn group_agents(providers: Option<&[Provider]>, settings: &Value, config: &Value) -> Agents {
    let mut agents = Agents {
        checking: providers.is_none(),
        ..Agents::default()
    };
    let mut found: Vec<(u8, Provider)> = Vec::new();
    for provider in providers.unwrap_or_default() {
        if !driver_allowed(config, &provider.driver) {
            continue;
        }
        let state = agent_state(provider, settings);
        if state == AgentState::Ready {
            agents.ready_count += 1;
        }
        if state == AgentState::Checking {
            agents.checking = true;
        }
        match found_order(state) {
            Some(order) => found.push((order, provider.clone())),
            None => agents.available.push(provider.clone()),
        }
    }
    found.sort_by(|(oa, a), (ob, b)| oa.cmp(ob).then_with(|| by_name(&agent_name(a), &agent_name(b))));
    agents.available.sort_by(|a, b| by_name(&agent_name(a), &agent_name(b)));
    agents.found = found.into_iter().map(|(_, p)| p).collect();
    agents
}

/// `turnedOnInstance`: older settings can keep `enabled: false` inside `config` too.
pub fn turned_on_instance(mut instance: Value) -> Value {
    if !instance.is_object() {
        instance = json!({});
    }
    instance["enabled"] = json!(true);
    if config_enabled_flag(instance.get("config")) == Some(false) {
        instance["config"]["enabled"] = json!(true);
    }
    instance
}

/// `withProviderUsageAccess`.
pub fn with_usage_access(instance: Option<&Value>, driver: &str, access: &str) -> Value {
    let mut instance = instance.cloned().unwrap_or_else(|| json!({"driver": driver}));
    instance["usageAccess"] = json!(access);
    instance
}

/// `isBrokenVersion`: a CLI the server knows is broken for T3 Code; Settings updates it.
pub fn is_broken_version(provider: &Provider) -> bool {
    provider.installed && compatibility_broken(provider)
}

/// `isInstallableDriver`: Claude Code and Codex install and sign in from a terminal.
pub fn is_installable(driver: &str) -> bool {
    matches!(driver, "codex" | "claudeAgent")
}

/// `AgentSessionSource`: the agents whose history the scan reads, in the scan's order.
pub const IMPORT_SOURCES: [&str; 3] = ["claudeAgent", "codex", "pi"];

/// `IMPORT_SOURCE_NAMES`.
pub fn import_source_name(source: &str) -> &'static str {
    match source {
        "claudeAgent" => "Claude Code",
        "codex" => "Codex",
        _ => "Pi",
    }
}

pub fn is_import_source(driver: &str) -> bool {
    IMPORT_SOURCES.contains(&driver)
}

/// `Intl.ListFormat(en, conjunction)`.
pub fn conjunction(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// `useImportSourcesLabel`: the scan reads only agents that are on, so name only those.
pub fn import_sources(providers: &[Provider]) -> (usize, String) {
    let names: Vec<&str> = IMPORT_SOURCES
        .iter()
        .filter(|source| providers.iter().any(|p| p.enabled && p.driver == **source))
        .map(|source| import_source_name(source))
        .collect();
    (names.len(), conjunction(&names))
}

/// `cliTerminalStep`: what "Use existing CLI" does next for Codex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliStep {
    Wait,
    Open,
    Done,
}

pub fn cli_terminal_step(provider: &Provider, settings: &Value) -> CliStep {
    if provider.raw.pointer("/setup/canAuthenticate").and_then(Value::as_bool) == Some(true) {
        return CliStep::Wait;
    }
    let state = agent_state(provider, settings);
    if state == AgentState::Checking {
        return CliStep::Wait;
    }
    if is_broken_version(provider) {
        return CliStep::Done;
    }
    if provider.installed && auth_status(provider) == Some("authenticated") {
        return CliStep::Done;
    }
    let fixable = matches!(state, AgentState::Install | AgentState::SignIn)
        || (state == AgentState::Attention && provider.is_available);
    if fixable { CliStep::Open } else { CliStep::Done }
}

/// `codexNeedsSetup`: whether Codex's row opens its setup card.
pub fn codex_needs_setup(provider: &Provider, settings: &Value) -> bool {
    if provider.driver != "codex"
        || auth_status(provider) == Some("authenticated")
        || is_broken_version(provider)
    {
        return false;
    }
    let state = agent_state(provider, settings);
    matches!(state, AgentState::Install | AgentState::SignIn)
        || (state == AgentState::Attention && provider.is_available)
}

/// `providerAuthLabel`.
fn auth_label(provider: &Provider) -> Option<String> {
    let auth = provider.raw.get("auth")?;
    if str_field(auth, "type") == Some("customEndpoint") {
        return Some(t("Custom API endpoint"));
    }
    str_field(auth, "label").or(str_field(auth, "type")).map(str::to_owned)
}

/// `getProviderSummary(provider).headline`.
pub fn summary_headline(provider: &Provider) -> String {
    if !provider.enabled || provider.status == "disabled" {
        return t_ctx("Disabled", "provider status");
    }
    if !provider.installed {
        return t_ctx("Not found", "provider status, CLI is missing");
    }
    let auth = provider.raw.get("auth");
    if auth_status(provider) == Some("unauthenticated") {
        return match auth_label(provider) {
            Some(label) => t_with("Not authenticated · {method}", &[("method", &label)]),
            None => t("Not authenticated"),
        };
    }
    let auth_type = auth.and_then(|a| str_field(a, "type"));
    let antigravity_unchecked = provider.driver == "antigravity"
        && provider.status == "warning"
        && auth_status(provider).unwrap_or("unknown") == "unknown"
        && matches!(auth_type, None | Some("oauth-personal" | "oauth-business"));
    if antigravity_unchecked {
        return t("Installed · Sign-in not checked");
    }
    match provider.status.as_str() {
        "warning" => return t("Needs attention"),
        "error" => return t_ctx("Unavailable", "provider status"),
        _ => {}
    }
    if auth_status(provider) == Some("authenticated") {
        return match auth_label(provider) {
            Some(label) => t_with("Authenticated · {method}", &[("method", &label)]),
            None => t("Authenticated"),
        };
    }
    t_ctx("Available", "provider status")
}

/// `AgentRow`'s detail line: Claude Code and Codex rows show Install or Set up instead; other
/// agents that are on say why not. Grid rows let the button carry the state.
pub fn agent_detail(provider: &Provider, state: AgentState, compact: bool) -> Option<String> {
    let broken = is_broken_version(provider)
        .then(|| provider.raw.pointer("/compatibilityAdvisory/message").and_then(Value::as_str))
        .flatten()
        .map(str::to_owned);
    match state {
        AgentState::Install => (!is_installable(&provider.driver)).then(|| t("Not installed")),
        _ if compact => None,
        AgentState::Ready | AgentState::Checking => None,
        AgentState::Attention => Some(
            str_field(&provider.raw, "unavailableReason")
                .map(str::to_owned)
                .or(broken)
                .or_else(|| provider.message.clone())
                .unwrap_or_else(|| summary_headline(provider)),
        ),
        _ => Some(broken.unwrap_or_else(|| summary_headline(provider))),
    }
}

const SAFE_SHELL_BINARY: fn(char) -> bool =
    |c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | ':' | '\\' | '-');

/// `quoteProviderBinary`.
fn quote_binary(path: &str, fallback: &str, os: &str) -> String {
    if !path.is_empty() && path.chars().all(SAFE_SHELL_BINARY) && (os == "windows" || !path.contains('\\')) {
        return path.to_owned();
    }
    match os {
        "windows" => format!("& '{}'", path.replace('\'', "''")),
        "darwin" | "linux" => {
            if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
                format!("~/'{}'", rest.replace('\'', "'\"'\"'"))
            } else {
                format!("'{}'", path.replace('\'', "'\"'\"'"))
            }
        }
        _ => fallback.to_owned(),
    }
}

/// `resolveOnboardingProviderInstallCommand`: native installers that need no Node or npm.
pub fn install_command(driver: &str, os: &str) -> &'static str {
    match (driver, os == "windows") {
        ("claudeAgent", true) => "irm https://claude.ai/install.ps1 | iex",
        ("claudeAgent", false) => "curl -fsSL https://claude.ai/install.sh | bash",
        (_, true) => "irm https://chatgpt.com/codex/install.ps1 | iex",
        (_, false) => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
    }
}

/// `resolveOnboardingProviderLoginCommand`.
pub fn login_command(provider: &Provider, settings: &Value, os: &str) -> String {
    let binary = |fallback: &str| {
        settings
            .pointer("/providerInstances")
            .and_then(|m| m.get(&provider.instance_id))
            .and_then(|instance| instance.pointer("/config/binaryPath"))
            .and_then(Value::as_str)
            .unwrap_or(fallback)
            .to_owned()
    };
    match provider.driver.as_str() {
        "claudeAgent" => format!("{} auth login", quote_binary(&binary("claude"), "claude", os)),
        "codex" => format!("{} login", quote_binary(&binary("codex"), "codex", os)),
        other => other.to_owned(),
    }
}

/// `AgentSessionProjectGit`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Git {
    pub remote_key: Option<String>,
    pub repository: Option<String>,
}

/// `AgentSessionProjectCandidate` with the page's key.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    #[serde(skip)]
    pub key: String,
    pub path: String,
    pub title: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub thread_count: u64,
    #[serde(default)]
    pub last_active_at: Option<String>,
    /// Missing on servers predating git scans (treated as a repository); `null` for a folder.
    #[serde(default, deserialize_with = "present")]
    pub git: Option<Option<Git>>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<Git>>, D::Error> {
    Option::<Git>::deserialize(d).map(Some)
}

impl Candidate {
    fn is_folder(&self) -> bool {
        matches!(self.git, Some(None))
    }

    fn git(&self) -> Git {
        self.git.clone().flatten().unwrap_or_default()
    }
}

/// `AgentSessionScanResult`.
#[derive(Clone, Debug, Default)]
pub struct ScanResult {
    pub candidates: Vec<Candidate>,
    pub truncated: bool,
}

/// `onboardingProjectKey`.
pub fn project_key(environment_id: &str, path: &str) -> String {
    serde_json::to_string(&json!([environment_id, path])).unwrap_or_default()
}

impl ScanResult {
    pub fn parse(value: &Value, environment_id: &str) -> Self {
        let candidates = value
            .get("candidates")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| serde_json::from_value::<Candidate>(item.clone()).ok())
                    .map(|mut c| {
                        c.key = project_key(environment_id, &c.path);
                        c
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            candidates,
            truncated: value.get("truncated").and_then(Value::as_bool) == Some(true),
        }
    }
}

const RECENT_WINDOW_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const DEFAULT_SELECTION_MIN_THREADS: u64 = 3;

/// `partitionOnboardingProjects(...).recent`: active git projects from the last 30 days.
pub fn is_recent(candidate: &Candidate, now_ms: i64) -> bool {
    if candidate.is_folder() || candidate.thread_count < DEFAULT_SELECTION_MIN_THREADS {
        return false;
    }
    let Some(at) = super::timestamp_ms(candidate.last_active_at.as_deref()) else {
        return false;
    };
    at >= now_ms - RECENT_WINDOW_MS && at <= now_ms
}

/// `OnboardingProjectGroup`.
#[derive(Clone, Debug)]
pub struct Group {
    pub key: String,
    pub label: String,
    pub candidates: Vec<Candidate>,
    pub thread_count: u64,
    pub last_active_at: Option<String>,
}

/// `groupOnboardingProjects`: repositories by remote (or path), newest first, then other folders.
pub fn group_projects(candidates: &[Candidate]) -> (Vec<Group>, Vec<Candidate>) {
    let mut groups: Vec<Group> = Vec::new();
    let mut other = Vec::new();
    for candidate in candidates {
        if candidate.is_folder() {
            other.push(candidate.clone());
            continue;
        }
        let git = candidate.git();
        let key = match &git.remote_key {
            Some(remote) => format!("remote:{remote}"),
            None => format!("path:{}", candidate.path),
        };
        match groups.iter_mut().find(|g| g.key == key) {
            Some(group) => {
                group.candidates.push(candidate.clone());
                group.thread_count += candidate.thread_count;
                group.last_active_at = match (group.last_active_at.take(), &candidate.last_active_at) {
                    (None, right) => right.clone(),
                    (left, None) => left,
                    (Some(left), Some(right)) => Some(if left > *right { left } else { right.clone() }),
                };
            }
            None => groups.push(Group {
                key,
                label: git.repository.clone().unwrap_or_else(|| candidate.title.clone()),
                candidates: vec![candidate.clone()],
                thread_count: candidate.thread_count,
                last_active_at: candidate.last_active_at.clone(),
            }),
        }
    }
    groups.sort_by(|a, b| match (&a.last_active_at, &b.last_active_at) {
        (x, y) if x == y => by_name(&a.label, &b.label),
        (None, _) => std::cmp::Ordering::Greater,
        (_, None) => std::cmp::Ordering::Less,
        (Some(x), Some(y)) => y.cmp(x),
    });
    (groups, other)
}

/// `normalizeProjectPathForComparison`.
pub fn normalize_path(value: &str) -> String {
    let value = value.trim();
    let is_root = value == "/"
        || value == "\\"
        || (value.len() == 3 && value.as_bytes()[0].is_ascii_alphabetic() && &value[1..2] == ":" && matches!(&value[2..], "/" | "\\"));
    let mut trimmed = if value.is_empty() || is_root {
        value.to_owned()
    } else if value.starts_with('/') {
        value.trim_end_matches('/').to_owned()
    } else {
        value.trim_end_matches(['/', '\\']).to_owned()
    };
    if trimmed.is_empty() {
        trimmed = value.to_owned();
    }
    if trimmed.len() == 2 && trimmed.as_bytes()[0].is_ascii_alphabetic() && trimmed.ends_with(':') {
        trimmed.push('\\');
    }
    let drive = trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && &trimmed[1..2] == ":"
        && (trimmed.len() == 2 || matches!(&trimmed[2..3], "/" | "\\"));
    if drive || trimmed.starts_with("\\\\") {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed
    }
}

/// `resolveOnboardingProjectId`: the server's match, else a project at the same folder.
pub fn resolve_project_id(projects: &[Project], candidate: &Candidate) -> Option<String> {
    if let Some(id) = &candidate.project_id {
        return Some(id.clone());
    }
    let path = normalize_path(&candidate.path);
    if path.is_empty() {
        return None;
    }
    projects
        .iter()
        .find(|p| !p.workspace_root.is_empty() && normalize_path(&p.workspace_root) == path)
        .map(|p| p.id.clone())
}

/// `isNewOnboardingProject`: not a project yet, by the same rules as `resolve_project_id`.
pub fn is_new(projects: &[Project], candidate: &Candidate) -> bool {
    if candidate.project_id.is_some() {
        return false;
    }
    let path = normalize_path(&candidate.path);
    path.is_empty() || !projects.iter().any(|p| normalize_path(&p.workspace_root) == path)
}

/// `resolveOnboardingLandingProject`: the first pick that brought history, else the first done.
pub fn landing_project(
    selection: &[String],
    with_history: &HashMap<String, String>,
    completed: &HashMap<String, String>,
) -> Option<String> {
    selection
        .iter()
        .find_map(|key| with_history.get(key))
        .or_else(|| selection.iter().find_map(|key| completed.get(key)))
        .cloned()
}

/// `splitOnboardingProjectPath`: the folder name, and the parent path before it.
pub fn split_path(path: &str) -> (String, String) {
    let bytes = path.as_bytes();
    let drive_root = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && path[2..].chars().all(|c| c == '/' || c == '\\');
    let unc_share = {
        let lead = path.chars().take_while(|c| *c == '/' || *c == '\\').count();
        lead == 2 && {
            let parts: Vec<&str> = path[2..].split(['/', '\\']).collect();
            parts.len() >= 2
                && !parts[0].is_empty()
                && !parts[1].is_empty()
                && parts[2..].iter().all(|p| p.is_empty())
        }
    };
    if drive_root || unc_share {
        return (path.to_owned(), String::new());
    }
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return (path.to_owned(), String::new());
    }
    match trimmed.rfind(['/', '\\']) {
        None => (trimmed.to_owned(), String::new()),
        Some(index) => (trimmed[index + 1..].to_owned(), trimmed[..=index].to_owned()),
    }
}

/// `formatRelativeTime(...).value`, or "now" under a minute (`ImportRowMeta`).
pub fn age(iso: Option<&str>, now_ms: i64) -> String {
    let Some(at) = super::timestamp_ms(iso) else {
        return String::new();
    };
    let minutes = (now_ms - at).max(0) / 60_000;
    match minutes {
        0 => "now".into(),
        1..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

/// `WelcomeImportSelection`: a computer's project choices, kept until setup finishes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    /// Projects listed when the selection changed; projects found later get the defaults.
    pub known_keys: Vec<String>,
    pub keys: Vec<String>,
    /// Unchecking the main box also leaves out projects found later, until it is checked again.
    pub opted_out: bool,
}

/// `welcomeImportSelectionKey`: the web's local storage key, kept in the client preferences.
pub fn selection_key(environment_id: &str) -> String {
    format!("t3code:welcome-import-selection:{environment_id}")
}

/// `useProjectImport`'s `selected`: saved picks for projects it knew, recent new ones otherwise.
pub fn selected<'a>(
    candidates: &'a [Candidate],
    selection: Option<&Selection>,
    recent_new: &dyn Fn(&Candidate) -> bool,
) -> Vec<&'a Candidate> {
    if selection.is_some_and(|s| s.opted_out) {
        return Vec::new();
    }
    candidates
        .iter()
        .filter(|c| match selection {
            Some(s) if s.known_keys.contains(&c.key) => s.keys.contains(&c.key),
            _ => recent_new(c),
        })
        .collect()
}

/// `FirstRunDecision`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Pending,
    App,
    Wizard,
}

/// `FirstRunGateState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateState {
    pub decision: Decision,
    pub stalled: bool,
}

/// `transitionFirstRunGateState` with an evidence event; a decision never falls back to pending.
pub fn with_evidence(state: GateState, decision: Decision) -> GateState {
    if decision == Decision::Pending || state.decision == decision {
        return state;
    }
    GateState {
        decision,
        stalled: false,
    }
}

/// `transitionFirstRunGateState` with the timeout event.
pub fn with_timeout(state: GateState) -> GateState {
    if state.decision == Decision::Pending && !state.stalled {
        GateState {
            stalled: true,
            ..state
        }
    } else {
        state
    }
}

/// `ServerLifecycleWelcomePayload`, the parts the gate reads.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerWelcome {
    pub cwd: Option<String>,
    pub bootstrap_status: Option<String>,
    pub bootstrap_project_id: Option<String>,
    pub bootstrap_thread_id: Option<String>,
    pub bootstrap_project_created: Option<bool>,
    pub bootstrap_thread_created: Option<bool>,
}

/// `isFreshFirstRunWorkspace`: the server's own cwd bootstrap project and thread still count as
/// empty, so `npx t3` users see setup.
pub fn is_fresh_workspace(
    welcome: Option<&ServerWelcome>,
    server_cwd: Option<&str>,
    projects: &[Project],
    threads: &[ThreadShell],
) -> bool {
    if projects.len() > 1 || threads.len() > 1 {
        return false;
    }
    let welcome = welcome.cloned().unwrap_or_default();
    let project = projects.first();
    if let Some(project) = project {
        let matches = welcome.bootstrap_project_created == Some(true)
            && welcome.bootstrap_project_id.as_deref() == Some(project.id.as_str())
            && server_cwd.is_some_and(|cwd| normalize_path(&project.workspace_root) == normalize_path(cwd));
        if !matches {
            return false;
        }
    }
    let Some(thread) = threads.first() else {
        return true;
    };
    // `latestRun` and `runtime` stay null until the thread's first run.
    project.is_some_and(|p| thread.project_id == p.id)
        && welcome.bootstrap_thread_created == Some(true)
        && welcome.bootstrap_thread_id.as_deref() == Some(thread.id.as_str())
        && thread.latest_run_id.is_none()
        && thread.latest_user_message_at.is_none()
}

/// What `resolveFirstRunDecision` reads, for one primary computer.
pub struct GateEvidence {
    pub completed: bool,
    /// The shell snapshot arrived and the stream is live.
    pub bootstrapped: bool,
    /// The lifecycle welcome arrived and its bootstrap is not pending.
    pub provenance: bool,
    pub config: bool,
    pub fresh: bool,
    pub projects: usize,
    pub threads: usize,
}

/// `resolveFirstRunDecision`: the decision, and whether to save setup as done.
pub fn resolve_decision(e: &GateEvidence) -> (Decision, bool) {
    if e.completed {
        return (Decision::App, false);
    }
    if e.projects > 1 || e.threads > 1 {
        return (Decision::App, e.bootstrapped && e.config);
    }
    if !e.bootstrapped || !e.provenance || !e.config {
        return (Decision::Pending, false);
    }
    if e.fresh {
        (Decision::Wizard, false)
    } else {
        (Decision::App, true)
    }
}

/// The plural copy the page shows.
pub fn plural(count: usize, one: &str, other: &str) -> String {
    if count == 1 { one } else { other }.replace("{count}", &count.to_string())
}

/// `useProjectImport`'s warning after a run that left something out.
pub fn import_warning(imported: usize, skipped: usize) -> String {
    let imported_text = || {
        t_with(
            "{count, plural, one {Imported {count} thread.} other {Imported {count} threads.}}",
            &[("count", &number(imported))],
        )
    };
    let skipped_text = || {
        t_with(
            "{count, plural, one {{count} thread could not be imported.} other {{count} threads could not be imported.}}",
            &[("count", &number(skipped))],
        )
    };
    if imported > 0 && skipped > 0 {
        format!("{} {}", imported_text(), skipped_text())
    } else if skipped > 0 {
        skipped_text()
    } else if imported > 0 {
        t_with(
            "{count, plural, one {Imported {count} thread. Some thread history could not be imported.} other {Imported {count} threads. Some thread history could not be imported.}}",
            &[("count", &number(imported))],
        )
    } else {
        t("Could not import thread history.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(raw: Value) -> Provider {
        let mut config = crate::model::config::ServerConfig::default();
        config.apply(&json!({"type": "snapshot", "config": {"providers": [raw]}}));
        config.providers.remove(0)
    }

    fn candidate(path: &str, git: Option<Option<(&str, &str)>>, threads: u64, at: Option<&str>) -> Candidate {
        let mut raw = json!({"path": path, "title": path.rsplit('/').next().unwrap(), "sources": ["codex"], "threadCount": threads, "lastActiveAt": at, "alreadyImported": false});
        if let Some(git) = git {
            raw["git"] = match git {
                Some((remote, repo)) => json!({"remoteKey": remote, "repository": repo}),
                None => Value::Null,
            };
        }
        let mut c: Candidate = serde_json::from_value(raw).unwrap();
        c.key = project_key("env", path);
        c
    }

    #[test]
    fn agents_split_into_found_and_available() {
        let settings = json!({"providerInstances": {"devReplay": {"driver": "acpRegistry"}}});
        let providers = vec![
            provider(json!({"instanceId": "devReplay", "driver": "acpRegistry", "displayName": "Replay (dev)", "status": "ready", "installed": true, "enabled": true, "auth": {"status": "unknown"}})),
            provider(json!({"instanceId": "claudeAgent", "driver": "claudeAgent", "displayName": "Claude", "status": "ready", "installed": true, "enabled": true, "auth": {"status": "authenticated"}})),
            provider(json!({"instanceId": "codex", "driver": "codex", "displayName": "Codex", "status": "error", "installed": false, "enabled": true, "auth": {"status": "unknown"}})),
            provider(json!({"instanceId": "fx", "driver": "fx", "displayName": "fx", "status": "disabled", "installed": false, "enabled": false, "auth": {"status": "unknown"}})),
            provider(json!({"instanceId": "cursor", "driver": "cursor", "displayName": "Cursor", "status": "disabled", "installed": false, "enabled": false, "auth": {"status": "unknown"}})),
        ];
        let agents = group_agents(Some(&providers), &settings, &json!({}));
        let names = |list: &[Provider]| list.iter().map(agent_name).collect::<Vec<_>>();
        assert_eq!(names(&agents.found), ["Claude", "Replay (dev)"]);
        assert_eq!(names(&agents.available), ["Codex", "Cursor", "fx"]);
        assert_eq!(agents.ready_count, 2);
        assert!(!agents.checking);
        assert_eq!(agent_state(&agents.available[0], &settings), AgentState::Install);
        assert!(codex_needs_setup(&agents.available[0], &settings));
        assert_eq!(agent_state(&agents.available[2], &settings), AgentState::Disabled);
        assert!(group_agents(None, &Value::Null, &json!({})).checking);
    }

    #[test]
    fn turning_on_clears_both_flags() {
        let on = turned_on_instance(json!({"driver": "fx", "enabled": false, "config": {"enabled": false, "x": 1}}));
        assert_eq!(on, json!({"driver": "fx", "enabled": true, "config": {"enabled": true, "x": 1}}));
        assert!(instance_enabled(&json!({"providerInstances": {"fx": on}}), "fx"));
        assert!(!instance_enabled(&json!({"providerInstances": {"fx": {"driver": "fx"}}}), "fx"));
        assert!(instance_enabled(&json!({"providerInstances": {}}), "codex"));
    }

    #[test]
    fn display_names_follow_the_web() {
        let p = provider(json!({"instanceId": "codex_work", "driver": "codex", "displayName": "Codex"}));
        assert_eq!(agent_name(&p), "Codex Work");
        let p = provider(json!({"instanceId": "muse", "driver": "muse"}));
        assert_eq!(agent_name(&p), "Muse Code");
    }

    #[test]
    fn projects_group_by_remote_and_split_paths() {
        let now = 1_764_500_000_000;
        let fresh = "2025-11-29T00:00:00Z";
        let list = vec![
            candidate("/w/a", Some(Some(("gh/a", "t3/a"))), 5, Some(fresh)),
            candidate("/w/a-copy", Some(Some(("gh/a", "t3/a"))), 1, Some("2025-10-01T00:00:00Z")),
            candidate("/w/b", None, 3, None),
            candidate("/tmp/scratch", Some(None), 9, Some(fresh)),
        ];
        let (groups, other) = group_projects(&list);
        assert_eq!(groups.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(), ["t3/a", "b"]);
        assert_eq!(groups[0].thread_count, 6);
        assert_eq!(other.len(), 1);
        assert!(is_recent(&list[0], now));
        assert!(!is_recent(&list[1], now));
        assert!(!is_recent(&list[3], now));
        assert_eq!(split_path("/home/u/code/t3/"), ("t3".into(), "/home/u/code/".into()));
        assert_eq!(split_path("C:\\"), ("C:\\".into(), String::new()));
        assert_eq!(project_key("env", "/w/a"), r#"["env","/w/a"]"#);
    }

    #[test]
    fn saved_picks_win_for_known_projects() {
        let list = vec![candidate("/a", None, 3, None), candidate("/b", None, 3, None)];
        let saved = Selection {
            known_keys: vec![list[0].key.clone()],
            keys: vec![],
            opted_out: false,
        };
        let picked = selected(&list, Some(&saved), &|_| true);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].path, "/b");
        let out = Selection {
            opted_out: true,
            ..saved
        };
        assert!(selected(&list, Some(&out), &|_| true).is_empty());
    }

    #[test]
    fn first_run_waits_then_opens_setup_on_an_empty_workspace() {
        let mut evidence = GateEvidence {
            completed: false,
            bootstrapped: true,
            provenance: false,
            config: true,
            fresh: true,
            projects: 0,
            threads: 0,
        };
        assert_eq!(resolve_decision(&evidence), (Decision::Pending, false));
        evidence.provenance = true;
        assert_eq!(resolve_decision(&evidence), (Decision::Wizard, false));
        evidence.fresh = false;
        assert_eq!(resolve_decision(&evidence), (Decision::App, true));
        evidence.projects = 2;
        evidence.bootstrapped = false;
        assert_eq!(resolve_decision(&evidence), (Decision::App, false));
        let state = GateState {
            decision: Decision::Pending,
            stalled: false,
        };
        let stalled = with_timeout(state);
        assert!(stalled.stalled);
        assert_eq!(with_evidence(stalled, Decision::Pending), stalled);
        assert_eq!(with_evidence(stalled, Decision::Wizard).decision, Decision::Wizard);
        assert!(!with_evidence(stalled, Decision::Wizard).stalled);
    }

    #[test]
    fn the_bootstrap_project_still_counts_as_fresh() {
        let project: Project = serde_json::from_value(json!({"id": "p", "title": "x", "workspaceRoot": "/srv/x/"})).unwrap();
        let thread: ThreadShell = serde_json::from_value(json!({"id": "t", "projectId": "p", "title": "New", "status": "idle"})).unwrap();
        let welcome = ServerWelcome {
            bootstrap_project_id: Some("p".into()),
            bootstrap_thread_id: Some("t".into()),
            bootstrap_project_created: Some(true),
            bootstrap_thread_created: Some(true),
            ..Default::default()
        };
        assert!(is_fresh_workspace(Some(&welcome), Some("/srv/x"), std::slice::from_ref(&project), std::slice::from_ref(&thread)));
        assert!(!is_fresh_workspace(None, Some("/srv/x"), &[project], &[thread]));
        assert!(is_fresh_workspace(None, None, &[], &[]));
    }

    #[test]
    fn import_warnings_count_what_was_left_out() {
        assert_eq!(import_warning(2, 1), "Imported 2 threads. 1 thread could not be imported.");
        assert_eq!(import_warning(0, 0), "Could not import thread history.");
        assert_eq!(conjunction(&["Claude Code", "Codex", "Pi"]), "Claude Code, Codex, and Pi");
        assert_eq!(
            login_command(&provider(json!({"instanceId": "codex", "driver": "codex"})), &json!({"providerInstances": {"codex": {"config": {"binaryPath": "/opt/my codex"}}}}), "linux"),
            "'/opt/my codex' login"
        );
    }
}
