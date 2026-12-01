//! `subscribeServerConfig` (`packages/contracts/src/server.ts`): the snapshot, then provider,
//! settings and keybinding updates.

use super::str_field;
use crate::i18n::{t, t_ctx, t_with};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Model {
    pub slug: String,
    pub name: String,
    pub short_name: Option<String>,
    pub sub_provider: Option<String>,
    pub is_default: bool,
    pub is_legacy: bool,
    pub is_custom: bool,
    /// `badge: "new"`.
    pub is_new: bool,
    /// `capabilities.optionDescriptors`.
    pub options: Vec<Value>,
}

#[derive(Clone, Debug)]
pub struct Provider {
    pub instance_id: String,
    pub driver: String,
    pub display_name: String,
    pub enabled: bool,
    pub installed: bool,
    pub status: String,
    pub message: Option<String>,
    /// `availability !== "unavailable"`: the build has the driver and policy allows it.
    pub is_available: bool,
    /// `isProviderInstancePickerReady` in `apps/web/src/providerInstances.ts`.
    pub picker_ready: bool,
    pub models: Vec<Model>,
    pub supported_runtime_modes: Option<Vec<String>>,
    /// The whole `ServerProvider`, for the status details Settings shows.
    pub raw: Value,
}

impl Provider {
    fn parse(raw: &Value) -> Option<Self> {
        let models: Vec<Model> = raw
            .get("models")
            .and_then(Value::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(|m| {
                        Some(Model {
                            slug: str_field(m, "slug")?.to_owned(),
                            name: str_field(m, "name").or(str_field(m, "slug"))?.to_owned(),
                            short_name: str_field(m, "shortName").map(str::to_owned),
                            sub_provider: str_field(m, "subProvider").map(str::to_owned),
                            is_default: m.get("isDefault").and_then(Value::as_bool) == Some(true),
                            is_legacy: m.get("isLegacy").and_then(Value::as_bool) == Some(true),
                            is_custom: m.get("isCustom").and_then(Value::as_bool) == Some(true),
                            is_new: str_field(m, "badge") == Some("new"),
                            options: m
                                .pointer("/capabilities/optionDescriptors")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let driver = str_field(raw, "driver")?.to_owned();
        let enabled = raw.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        let installed = raw
            .get("installed")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let status = str_field(raw, "status").unwrap_or("ready").to_owned();
        let is_available = str_field(raw, "availability") != Some("unavailable");
        let sub_providers = raw.get("subProviders").and_then(Value::as_array);
        // A warning still offers the models of sub-providers that report no problem of their own.
        let healthy = enabled
            && is_available
            && (status == "ready"
                || (status == "warning"
                    && sub_providers.is_some_and(|subs| {
                        subs.iter()
                            .filter(|sub| sub.get("unavailableReason").is_none())
                            .filter_map(|sub| str_field(sub, "name"))
                            .any(|name| {
                                models
                                    .iter()
                                    .any(|m: &Model| m.sub_provider.as_deref() == Some(name))
                            })
                    })));
        let picker_ready = healthy
            || (enabled
                && is_available
                && sub_providers.is_none()
                && (raw.get("modelsRetained").and_then(Value::as_bool) == Some(true)
                    || (status == "warning"
                        && installed
                        && raw.pointer("/auth/status").and_then(Value::as_str)
                            == Some("authenticated")
                        && !models.is_empty())));
        Some(Self {
            instance_id: str_field(raw, "instanceId")?.to_owned(),
            display_name: str_field(raw, "displayName")
                .map(str::to_owned)
                .unwrap_or_else(|| driver_label(&driver).to_owned()),
            driver,
            enabled,
            installed,
            status,
            message: str_field(raw, "message")
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_owned),
            is_available,
            picker_ready,
            models,
            supported_runtime_modes: raw
                .get("supportedRuntimeModes")
                .and_then(Value::as_array)
                .map(|m| {
                    m.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                }),
            raw: raw.clone(),
        })
    }

    pub fn available(&self) -> bool {
        self.enabled && self.installed && self.status != "error" && self.status != "disabled"
    }

    /// The default instance of a driver shares its name and sorts first.
    pub fn is_driver_default(&self) -> bool {
        self.instance_id == self.driver
    }

    /// `resolveProjectDefaultProviderModelSelection`'s model pick.
    pub fn default_model(&self) -> Option<&Model> {
        self.models
            .iter()
            .find(|m| m.is_default && !m.is_custom)
            .or_else(|| self.models.iter().find(|m| !m.is_custom))
            .or_else(|| self.models.first())
    }

    pub fn model(&self, slug: &str) -> Option<&Model> {
        self.models.iter().find(|m| m.slug == slug)
    }

    /// Why the picker cannot use this instance (`describeUnavailableInstance`).
    pub fn unavailable_label(&self) -> String {
        let label = ("label", self.display_name.as_str());
        if (!self.enabled && self.is_available) || self.status == "disabled" {
            return t_with("{label}: Disabled in settings.", &[label]);
        }
        if self.status == "ready" && self.is_available {
            return self.display_name.clone();
        }
        let message = self.message.as_deref().map(str::trim).filter(|m| !m.is_empty());
        match (self.status.as_str(), message) {
            ("error", Some(message)) => t_with("{label}: Unavailable. {message}", &[label, ("message", message)]),
            ("warning", Some(message)) => t_with("{label}: Limited. {message}", &[label, ("message", message)]),
            (_, Some(message)) => t_with("{label}: Not ready. {message}", &[label, ("message", message)]),
            ("error", None) => t_with("{label}: Unavailable.", &[label]),
            ("warning", None) => t_with("{label}: Limited.", &[label]),
            (_, None) => t_with("{label}: Not ready.", &[label]),
        }
    }
}

const FAMILY_PREFIXES: [&str; 6] = ["Claude ", "GPT-", "GPT ", "Gemini ", "Muse ", "Grok "];
const VARIANT_WORDS: &[&str] = &[
    "pro",
    "flash",
    "mini",
    "max",
    "lite",
    "nano",
    "ultra",
    "plus",
    "fast",
    "turbo",
    "preview",
    "latest",
    "thinking",
    "reasoning",
    "build",
    "code",
    "image",
    "vision",
    "audio",
    "live",
    "custom",
    "tools",
    "exp",
    "experimental",
    "chat",
    "tts",
    "stt",
    "non",
    "transcribe",
];

fn is_version(word: &str) -> bool {
    let word = word.strip_prefix(['v', 'V']).unwrap_or(word);
    let word = word
        .strip_suffix(|c: char| c.is_ascii_lowercase())
        .unwrap_or(word);
    !word.is_empty()
        && word
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn non_version_words(text: &str) -> Vec<String> {
    let mut cleaned = String::new();
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => cleaned.push(c),
            _ => {}
        }
    }
    cleaned
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|w| !w.is_empty() && !is_version(w))
        .map(str::to_owned)
        .collect()
}

fn names_model(text: &str) -> bool {
    non_version_words(text)
        .iter()
        .any(|w| !VARIANT_WORDS.contains(&w.to_lowercase().as_str()))
}

fn native_families(driver: &str) -> &'static [&'static str] {
    match driver {
        "codex" => &["GPT-", "GPT "],
        "claudeAgent" => &["Claude "],
        "antigravity" => &["Gemini "],
        _ => &[],
    }
}

/// `modelShortName` from `packages/provider-core/src/modelShortName.ts`.
pub fn model_short_name(name: &str, driver: &str) -> String {
    let unprefixed = match name.find(": ") {
        Some(index) if index <= 25 && name.starts_with(|c: char| c.is_ascii_uppercase()) => {
            &name[index + 2..]
        }
        _ => name,
    };
    let families = native_families(driver);
    if let Some(prefix) = FAMILY_PREFIXES.iter().find(|p| unprefixed.starts_with(**p)) {
        let rest = unprefixed[prefix.len()..].trim();
        let keep = if families.contains(prefix) {
            !non_version_words(rest).is_empty()
        } else {
            names_model(rest)
        };
        if keep {
            return if rest.contains(char::is_whitespace) {
                rest.to_owned()
            } else {
                rest.replace('-', " ")
            };
        }
    }
    if names_model(unprefixed) {
        unprefixed.to_owned()
    } else {
        name.to_owned()
    }
}

pub fn driver_label(driver: &str) -> &str {
    match driver {
        "codex" => "Codex",
        "claudeAgent" | "claude" => "Claude",
        "cursor" => "Cursor",
        "opencode" => "OpenCode",
        "grok" => "Grok",
        "pi" => "Pi",
        "kiro" => "Kiro",
        "antigravity" => "Antigravity",
        "acpRegistry" => "ACP",
        other => other,
    }
}

#[derive(Default)]
pub struct ServerConfig {
    pub raw: Value,
    pub providers: Vec<Provider>,
    pub settings: Value,
    /// `ResolvedKeybindingsConfig` as the server sent it.
    pub keybindings: Value,
    /// Bumped each time `keybindings` changes, so the keymap rebinds only then.
    pub keybindings_revision: u64,
    /// `issues`: what the server could not read from `keybindings.json`.
    pub issues: Value,
    /// Counts `keybindingsUpdated` events, each of which may warn about `issues`.
    pub keybindings_events: u64,
    pub host_pressure: Option<Value>,
}

impl ServerConfig {
    /// Applies one `ServerConfigStreamEvent`.
    pub fn apply(&mut self, event: &Value) {
        match str_field(event, "type") {
            Some("snapshot") => {
                let config = event.get("config").cloned().unwrap_or(Value::Null);
                self.settings = config.get("settings").cloned().unwrap_or(Value::Null);
                self.set_keybindings(config.get("keybindings").cloned().unwrap_or(Value::Null));
                self.issues = config.get("issues").cloned().unwrap_or(Value::Null);
                self.set_providers(config.get("providers"));
                if let Some(pressure) = config.get("hostPressure") {
                    self.host_pressure = Some(pressure.clone());
                }
                // A reconnect's snapshot has no palettes or usage-limit sources; keep the last
                // published ones until the server sends them again, as the web does.
                let carried = ["environmentThemes", "usageLimitSources"]
                    .map(|key| (key, self.raw.get(key).cloned()));
                self.raw = config;
                if let Some(raw) = self.raw.as_object_mut() {
                    for (key, value) in carried {
                        if let Some(value) = value {
                            raw.entry(key).or_insert(value);
                        }
                    }
                }
            }
            Some("providerStatuses") => self.set_providers(event.pointer("/payload/providers")),
            Some("providerStatusDeltas") => {
                if let Some(deltas) = event.pointer("/payload/providers").and_then(Value::as_array) {
                    let list: Vec<Value> =
                        deltas.iter().filter_map(|delta| self.with_held_lists(delta)).collect();
                    self.providers = list.iter().filter_map(Provider::parse).collect();
                }
            }
            Some("usageLimitSourcesUpdated") => {
                if let (Some(sources), Some(raw)) =
                    (event.pointer("/payload/sources"), self.raw.as_object_mut())
                {
                    raw.insert("usageLimitSources".into(), sources.clone());
                }
            }
            Some("settingsUpdated") => {
                if let Some(settings) = event.pointer("/payload/settings") {
                    self.settings = settings.clone();
                }
            }
            Some("hostPressureUpdated") => self.host_pressure = event.get("payload").cloned(),
            // Snapshots never carry the published palettes; this event does.
            Some("environmentThemesUpdated") => {
                if let (Some(themes), Some(raw)) =
                    (event.pointer("/payload/themes"), self.raw.as_object_mut())
                {
                    raw.insert("environmentThemes".into(), themes.clone());
                }
            }
            Some("keybindingsUpdated") => {
                if let Some(keybindings) = event.pointer("/payload/keybindings") {
                    self.set_keybindings(keybindings.clone());
                }
                if let Some(issues) = event.pointer("/payload/issues") {
                    self.issues = issues.clone();
                }
                self.keybindings_events += 1;
            }
            _ => {}
        }
    }

    fn set_keybindings(&mut self, keybindings: Value) {
        if keybindings != self.keybindings {
            self.keybindings = keybindings;
            self.keybindings_revision += 1;
        }
    }

    /// `applyServerProviderDeltas`: a delta leaves out the lists that did not change. A list
    /// this client never held cannot be rebuilt, so that provider is dropped.
    fn with_held_lists(&self, delta: &Value) -> Option<Value> {
        let held = self.provider(str_field(delta, "instanceId")?).map(|p| &p.raw);
        let mut full = delta.clone();
        for key in ["models", "slashCommands", "skills"] {
            if full.get(key).is_none() {
                let list = held?.get(key).cloned().unwrap_or_else(|| Value::Array(Vec::new()));
                full.as_object_mut()?.insert(key.into(), list);
            }
        }
        Some(full)
    }

    fn set_providers(&mut self, providers: Option<&Value>) {
        if let Some(list) = providers.and_then(Value::as_array) {
            self.providers = list.iter().filter_map(Provider::parse).collect();
        }
    }

    pub fn provider(&self, instance_id: &str) -> Option<&Provider> {
        self.providers.iter().find(|p| p.instance_id == instance_id)
    }

    /// Instances grouped by driver with each driver's default instance first.
    pub fn picker_providers(&self) -> Vec<&Provider> {
        let mut drivers: Vec<&str> = Vec::new();
        for provider in &self.providers {
            if !drivers.contains(&provider.driver.as_str()) {
                drivers.push(&provider.driver);
            }
        }
        let mut ordered = Vec::new();
        for driver in drivers {
            let mut group: Vec<&Provider> = self
                .providers
                .iter()
                .filter(|p| p.driver == driver && p.enabled)
                .collect();
            group.sort_by_key(|p| !p.is_driver_default());
            ordered.extend(group);
        }
        ordered
    }

    /// `settings.favorites` (`ModelFavorites`): instance id and model slug pairs.
    pub fn favorites(&self) -> Vec<(String, String)> {
        self.settings
            .get("favorites")
            .and_then(Value::as_array)
            .map(|favorites| {
                favorites
                    .iter()
                    .filter_map(|f| {
                        Some((
                            str_field(f, "provider")?.to_owned(),
                            str_field(f, "model")?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Applies a favorite change locally until the settings stream confirms it.
    pub fn set_favorite(&mut self, instance_id: &str, slug: &str, favorite: bool) {
        let mut favorites: Vec<Value> = self
            .favorites()
            .into_iter()
            .filter(|(provider, model)| provider != instance_id || model != slug)
            .map(|(provider, model)| serde_json::json!({"provider": provider, "model": model}))
            .collect();
        if favorite {
            favorites.push(serde_json::json!({"provider": instance_id, "model": slug}));
        }
        if let Some(settings) = self.settings.as_object_mut() {
            settings.insert("favorites".into(), Value::Array(favorites));
        }
    }

    /// The models an instance offers in pickers (`getAppModelOptionsForInstance`): hidden
    /// built-in models dropped, the user's order applied.
    pub fn model_options<'a>(&self, provider: &'a Provider) -> Vec<&'a Model> {
        let preferences = self.settings.pointer(&format!(
            "/providerModelPreferences/{}",
            provider.instance_id
        ));
        let list = |key: &str| -> Vec<&str> {
            preferences
                .and_then(|p| p.get(key))
                .and_then(Value::as_array)
                .map(|v| v.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default()
        };
        let hidden = list("hiddenModels");
        let order = list("modelOrder");
        let mut models: Vec<&Model> = provider
            .models
            .iter()
            .filter(|m| m.is_custom || !hidden.contains(&m.slug.as_str()))
            .filter(|m| provider.driver != "antigravity" || m.slug != "antigravity-default")
            .collect();
        models.sort_by_key(|m| {
            order
                .iter()
                .position(|slug| *slug == m.slug)
                .unwrap_or(usize::MAX)
        });
        models
    }

    /// The model a new thread starts on when the project names none.
    pub fn default_model_selection(&self) -> Option<Value> {
        if let Some(fallback) = self
            .settings
            .get("fallbackModelSelection")
            .filter(|v| !v.is_null())
        {
            return Some(fallback.clone());
        }
        let provider = self
            .picker_providers()
            .into_iter()
            .find(|p| p.available())?;
        let model = provider.default_model()?;
        Some(serde_json::json!({"instanceId": provider.instance_id, "model": model.slug}))
    }

    pub fn default_runtime_mode(&self) -> String {
        str_field(&self.settings, "defaultRuntimeMode")
            .unwrap_or("full-access")
            .to_owned()
    }

    pub fn environment_label(&self) -> String {
        self.raw
            .pointer("/environment/label")
            .and_then(Value::as_str)
            .map_or_else(|| t_ctx("Local", "machine location"), str::to_owned)
    }

    pub fn capability(&self, name: &str) -> bool {
        self.raw
            .pointer(&format!("/environment/capabilities/{name}"))
            .and_then(Value::as_bool)
            == Some(true)
            || self.raw.get(name).and_then(Value::as_bool) == Some(true)
    }
    /// The reasoning level shown beside the model: the selection's, else the model's default.
    pub fn effort_label(&self, selection: &Value) -> Option<String> {
        let instance = str_field(selection, "instanceId")?;
        let slug = str_field(selection, "model")?;
        let model = self.provider(instance)?.model(slug)?;
        let descriptor = model.options.iter().find(|d| {
            matches!(str_field(d, "id"), Some("effort" | "reasoningEffort"))
                && str_field(d, "type") == Some("select")
        })?;
        let id = str_field(descriptor, "id")?;
        let chosen = selection
            .get("options")
            .and_then(Value::as_array)
            .and_then(|o| o.iter().find(|o| str_field(o, "id") == Some(id)))
            .and_then(|o| str_field(o, "value"));
        let options = descriptor.get("options")?.as_array()?;
        let option = match chosen {
            Some(value) => options.iter().find(|o| str_field(o, "id") == Some(value)),
            None => options
                .iter()
                .find(|o| o.get("isDefault").and_then(Value::as_bool) == Some(true)),
        }?;
        str_field(option, "label").map(str::to_owned)
    }


    /// The label a model selection shows on the composer trigger (`getTriggerDisplayModelName`).
    pub fn model_label(&self, selection: &Value) -> String {
        let instance = str_field(selection, "instanceId").unwrap_or("");
        let slug = str_field(selection, "model").unwrap_or("");
        let provider = self.provider(instance);
        match provider.and_then(|p| p.model(slug)) {
            Some(model) => {
                let driver = provider.map(|p| p.driver.as_str()).unwrap_or("");
                let short = model
                    .short_name
                    .clone()
                    .unwrap_or_else(|| model_short_name(&model.name, driver));
                match &model.sub_provider {
                    Some(sub) => short
                        .strip_prefix(sub.as_str())
                        .map(|rest| {
                            rest.trim_start_matches([' ', '.', ':', '/', '-'])
                                .to_owned()
                        })
                        .filter(|rest| !rest.is_empty())
                        .unwrap_or(short),
                    None => short,
                }
            }
            None if slug.is_empty() => "Select model".into(),
            None => slug.to_owned(),
        }
    }
}

/// `apps/web/src/components/chat/runtimeModeConfig.ts`.
pub const RUNTIME_MODES: &[(&str, &str, &str)] = &[
    (
        "approval-required",
        "Supervised",
        "Ask before commands and file changes.",
    ),
    (
        "auto-accept-edits",
        "Auto-accept edits",
        "Auto-approve edits, ask before other actions.",
    ),
    (
        "auto",
        "Auto",
        "Supported providers approve routine actions; others still ask.",
    ),
    (
        "full-access",
        "Full access",
        "Allow commands and edits without prompts.",
    ),
];

/// A [`RUNTIME_MODES`] label in the active language (`runtimeModeConfig`).
pub fn runtime_mode_title(mode: &str) -> String {
    match mode {
        "approval-required" => t_ctx("Supervised", "permission mode, agent asks before acting"),
        "auto-accept-edits" => t("Auto-accept edits"),
        "auto" => t_ctx("Auto", "permission mode, provider approves routine actions"),
        _ => t("Full access"),
    }
}

/// A [`RUNTIME_MODES`] description in the active language.
pub fn runtime_mode_description(mode: &str) -> String {
    match mode {
        "approval-required" => t("Ask before commands and file changes."),
        "auto-accept-edits" => t("Auto-approve edits, ask before other actions."),
        "auto" => t("Supported providers approve routine actions; others still ask."),
        _ => t("Allow commands and edits without prompts."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_default_instance_and_model() {
        let mut config = ServerConfig::default();
        config.apply(&json!({"type": "snapshot", "config": {"settings": {}, "providers": [
            {"instanceId": "codex-work", "driver": "codex", "enabled": true, "installed": true, "status": "ready", "models": [{"slug": "a", "name": "A"}]},
            {"instanceId": "codex", "driver": "codex", "enabled": true, "installed": true, "status": "ready", "models": [{"slug": "b", "name": "B"}, {"slug": "c", "name": "C", "isDefault": true}]},
        ]}}));
        assert_eq!(config.picker_providers()[0].instance_id, "codex");
        assert_eq!(
            config.default_model_selection(),
            Some(json!({"instanceId": "codex", "model": "c"}))
        );
        assert_eq!(
            config.model_label(&json!({"instanceId": "codex", "model": "b"})),
            "B"
        );
    }

    #[test]
    fn stream_updates_read_their_payload() {
        let mut config = ServerConfig::default();
        let provider = |models: Value| {
            json!({"instanceId": "replay", "driver": "acpRegistry", "enabled": true, "installed": true,
                "status": "ready", "models": models, "slashCommands": [{"name": "plan"}]})
        };
        config.apply(&json!({"type": "snapshot", "config": {"settings": {}, "providers": [
            provider(json!([{"slug": "default", "name": "Default"}]))
        ]}}));
        config.apply(&json!({"type": "providerStatuses", "payload": {"providers": [
            provider(json!([{"slug": "showcase", "name": "Showcase"}]))
        ]}}));
        assert_eq!(config.providers[0].models[0].slug, "showcase");
        config.apply(&json!({"type": "providerStatusDeltas", "payload": {"providers": [
            {"instanceId": "replay", "driver": "acpRegistry", "enabled": true, "installed": true,
                "status": "warning"},
            {"instanceId": "unknown", "driver": "codex", "status": "ready"},
        ]}}));
        assert_eq!(config.providers.len(), 1);
        assert_eq!(config.providers[0].models[0].slug, "showcase");
        assert_eq!(config.providers[0].raw["status"], "warning");
        assert_eq!(config.providers[0].raw["slashCommands"][0]["name"], "plan");
        config.apply(&json!({"type": "settingsUpdated", "payload": {"settings": {"a": 1}}}));
        assert_eq!(config.settings["a"], 1);
        config.apply(&json!({"type": "keybindingsUpdated", "payload": {"keybindings": [], "issues": []}}));
        assert_eq!(config.keybindings, json!([]));
    }

    #[test]
    fn published_palettes_arrive_by_event_and_survive_a_reconnect_snapshot() {
        let mut config = ServerConfig::default();
        config.apply(&json!({"type": "snapshot", "config": {"settings": {}}}));
        let themes = json!([{"id": "dusk", "name": "Dusk", "appearance": "dark"}]);
        config.apply(&json!({"type": "environmentThemesUpdated", "payload": {"themes": themes}}));
        assert_eq!(config.raw["environmentThemes"], themes);
        config.apply(&json!({"type": "snapshot", "config": {"settings": {}}}));
        assert_eq!(config.raw["environmentThemes"], themes);
    }

    #[test]
    fn keybinding_updates_arrive_in_the_payload() {
        let mut config = ServerConfig::default();
        let rule = json!([{"command": "chat.new", "shortcut": {"key": "n", "metaKey": false, "ctrlKey": false, "shiftKey": false, "altKey": false, "modKey": true}}]);
        config.apply(&json!({"type": "snapshot", "config": {"settings": {}, "keybindings": rule, "issues": []}}));
        let revision = config.keybindings_revision;
        config.apply(&json!({"type": "snapshot", "config": {"settings": {}, "keybindings": rule, "issues": []}}));
        assert_eq!(config.keybindings_revision, revision);
        let issues = json!([{"kind": "keybindings.malformed-config", "message": "bad"}]);
        config.apply(&json!({"version": 1, "type": "keybindingsUpdated", "payload": {"keybindings": [], "issues": issues}}));
        assert_eq!(config.keybindings, json!([]));
        assert_eq!(config.issues, issues);
        assert_eq!(config.keybindings_revision, revision + 1);
    }

    #[test]
    fn short_names_drop_native_families() {
        assert_eq!(
            model_short_name("Claude Opus 5.5", "claudeAgent"),
            "Opus 5.5"
        );
        assert_eq!(model_short_name("GPT-6-astra", "codex"), "6 astra");
        assert_eq!(model_short_name("Claude Opus 5.5", "cursor"), "Opus 5.5");
        assert_eq!(model_short_name("Claude 5", "cursor"), "Claude 5");
        assert_eq!(
            model_short_name("OpenRouter: Llama 4", "openrouter"),
            "Llama 4"
        );
    }

    #[test]
    fn short_labels_name_the_selected_model() {
        let mut config = ServerConfig::default();
        config.apply(&json!({"type": "snapshot", "config": {"settings": {}, "providers": [
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "models": [{"slug": "opus", "name": "Claude Opus 5.5"}]},
        ]}}));
        let selection = json!({"instanceId": "claudeAgent", "model": "opus"});
        assert_eq!(config.model_label(&selection), "Opus 5.5");
    }

    #[test]
    fn picker_options_hide_and_order_models_and_track_favorites() {
        let mut config = ServerConfig::default();
        config.apply(&json!({"type": "snapshot", "config": {
            "settings": {
                "favorites": [{"provider": "codex", "model": "b"}],
                "providerModelPreferences": {"codex": {"hiddenModels": ["a"], "modelOrder": ["c", "b"]}},
            },
            "providers": [
                {"instanceId": "codex", "driver": "codex", "status": "ready", "models": [
                    {"slug": "a", "name": "A"}, {"slug": "b", "name": "B"}, {"slug": "c", "name": "C"}
                ]},
                {"instanceId": "kiro", "driver": "kiro", "status": "error", "message": "No binary", "models": []},
            ],
        }}));
        let codex = config.provider("codex").unwrap();
        let slugs: Vec<&str> = config
            .model_options(codex)
            .iter()
            .map(|m| m.slug.as_str())
            .collect();
        assert_eq!(slugs, ["c", "b"]);
        assert!(codex.picker_ready);
        let kiro = config.provider("kiro").unwrap();
        assert!(!kiro.picker_ready);
        assert_eq!(kiro.unavailable_label(), "Kiro: Unavailable. No binary");
        assert_eq!(config.favorites(), [("codex".to_owned(), "b".to_owned())]);
        config.set_favorite("codex", "c", true);
        config.set_favorite("codex", "b", false);
        assert_eq!(config.favorites(), [("codex".to_owned(), "c".to_owned())]);
    }
}
