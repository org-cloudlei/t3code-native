//! What the web reads from `providerClients` (`client-runtime/src/providerClients.ts` and each
//! provider package's `client.ts` and `settings.ts`): labels, the settings form each driver's
//! schema derives (`deriveProviderSettingsFields`), and the status helpers of `providerStatus.ts`.

use crate::i18n::t_jsx;
use crate::i18n::{t, t_ctx, t_with};
use crate::model::str_field;
use serde_json::{Value, json};

/// `ProviderSettingsFormControl`, for the controls the drivers' schemas use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Text,
    Password,
    Select,
}

/// One `ProviderSettingsFieldModel`.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub key: &'static str,
    pub control: Control,
    pub label: &'static str,
    pub description: Option<&'static str>,
    pub placeholder: Option<&'static str>,
    /// `clearWhenEmpty: "persist"`: an empty value is stored rather than removed.
    pub persist_empty: bool,
    /// `secretSetting`: a saved value arrives redacted and never shows.
    pub secret: bool,
    /// `SettingsSecretValue`: may name a secret provider reference instead of a value.
    pub accepts_reference: bool,
    pub options: &'static [(&'static str, &'static str)],
    /// `visibleWhen`: shown while `field` holds one of these values, or while it has a value.
    pub visible_when: Option<(&'static str, &'static [&'static str])>,
    /// The schema's check on a typed string; one it rejects is never stored.
    pub accepts: Option<fn(&str) -> bool>,
}

const fn text(key: &'static str, label: &'static str, description: &'static str) -> Field {
    Field {
        key,
        control: Control::Text,
        label,
        description: Some(description),
        placeholder: None,
        persist_empty: false,
        secret: false,
        accepts_reference: false,
        options: &[],
        visible_when: None,
        accepts: None,
    }
}

impl Field {
    const fn placeholder(mut self, placeholder: &'static str) -> Self {
        self.placeholder = Some(placeholder);
        self
    }

    const fn persist(mut self) -> Self {
        self.persist_empty = true;
        self
    }
}

/// `ProviderEnvironmentField`.
#[derive(Clone, Copy, Debug)]
pub struct EnvField {
    pub name: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub placeholder: &'static str,
}

/// `ProviderClientDefinition`.
#[derive(Debug)]
pub struct Driver {
    pub kind: &'static str,
    pub label: &'static str,
    pub fields: &'static [Field],
    pub environment_fields: &'static [EnvField],
    pub has_default_instance: bool,
    pub badge: Option<&'static str>,
    /// `false` lists the driver under Add provider's "Show more".
    pub featured: bool,
    /// ACP Registry entries for this same agent, left out of Add provider's Registry list.
    pub acp_registry_agent_ids: &'static [&'static str],
}

fn auto_compact_window(value: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || value == "1000000"
        || (value.len() == 6
            && value.starts_with(|c: char| ('1'..='9').contains(&c))
            && value.chars().all(|c| c.is_ascii_digit()))
}

const ANTIGRAVITY_GCP: Option<(&str, &[&str])> =
    Some(("authMethod", &["oauth-business", "agent-platform"]));

pub const IDLE_COMPACTION_MODES: [&str; 3] = ["onReturn", "beforeCacheExpires", "off"];

/// `IDLE_COMPACTION_MODE_LABELS`.
pub fn idle_compaction_label(mode: &str) -> String {
    match mode {
        "onReturn" => t("When you return"),
        "beforeCacheExpires" => t("Before the cache expires (beta)"),
        _ => t_ctx("Never", "idle thread compaction mode"),
    }
}

pub const ANTIGRAVITY_AUTH_METHODS: &[(&str, &str)] = &[
    ("oauth-personal", "Google account"),
    ("oauth-business", "Gemini Enterprise"),
    ("gemini-api-key", "Gemini API key"),
    ("agent-platform", "Agent Platform (Vertex AI)"),
];

/// `PACKAGE_FIELD_TEXT`: the field text the provider packages author in English that the web
/// translates. Any other text shows as authored.
pub fn field_text(text: &str) -> String {
    const PLAIN: &[&str] = &[
        "Binary path",
        "CODEX_HOME path",
        "Shadow home path",
        "Launch arguments",
        "CLAUDE_CONFIG_DIR path",
        "Auto-compact after",
        "Compact idle threads",
        "Sign-in method",
        "API key",
        "GCP project",
        "GCP location",
        "ACP source",
        "Registry agent ID",
        "Executable override",
        "Authentication method",
        "Server URL",
        "Server password",
        "Access token",
        "Atlassian account email",
        "API token",
        "Path to the Codex binary used by this instance.",
        "Custom Codex home and config directory.",
        "Account-specific Codex home. Keeps auth.json separate while sharing state from CODEX_HOME.",
        "Additional CLI arguments passed to codex app-server on session start.",
        "Path to the Claude binary used by this instance.",
        "Custom Claude home and config directory. Keeps .claude.json and .claude separate.",
        "Additional CLI arguments passed on session start.",
        "Compact after 100,000 to 1,000,000 tokens. Leave empty to use Claude's default.",
        "When to compact an idle thread over 200,000 tokens: after you return, just before its prompt cache expires, or never. Overrides the default in Providers > Advanced.",
        "Google account and Gemini Enterprise use your existing plan. Gemini API key and Agent Platform charge per use to your key or Google Cloud project.",
        "Gemini or Vertex AI express key. Stored separately on the host.",
        "Required for Gemini Enterprise. Agent Platform uses it when no API key is set.",
        "Region for Gemini Enterprise or Agent Platform.",
        "Custom ACP executable. Leave empty to select automatically.",
        "Agent identifier from the official ACP Registry, for example 'devin'.",
        "Executable on this environment. For registry agents, this overrides the distribution executable while keeping its arguments and environment.",
        "Optional ACP authentication method ID. By default, the first agent-managed method is selected.",
        "Path to the fx binary. All fx instances on this machine share its fx login.",
        "Path to the Grok CLI binary.",
        "Path to the Kiro CLI binary.",
        "Path to the Muse Code binary on this environment. Sign in with muse login on that host.",
        "Path to the OpenCode binary.",
        "Leave blank to let T3 Code spawn the server when needed.",
        "Stored separately on the host.",
        "Path to the Pi coding agent binary.",
        "Additional CLI arguments passed to pi --mode rpc on session start.",
        "e.g. --chrome",
        "e.g. 300000",
        "Registry default",
        "When you return",
        "Before the cache expires (beta)",
        "Use default",
        "Google account",
        "Gemini API key",
        "Local command",
        "Executable",
        "Executable name or path on this environment.",
        "e.g. dsh",
    ];
    match text {
        "Optional" => t_ctx("Optional", "placeholder of an optional settings field"),
        "Automatic" => t_ctx("Automatic", "placeholder, chosen automatically when empty"),
        "Never" => t_ctx("Never", "option, never compact idle threads"),
        "Token" => t_ctx("Token", "settings field, an access token"),
        _ if PLAIN.contains(&text) => t(text),
        _ => text.to_owned(),
    }
}

pub static DRIVERS: &[Driver] = &[
    Driver {
        kind: "codex",
        label: "Codex",
        fields: &[
            text(
                "binaryPath",
                "Binary path",
                "Path to the Codex binary used by this instance.",
            )
            .placeholder("codex"),
            text(
                "homePath",
                "CODEX_HOME path",
                "Custom Codex home and config directory.",
            )
            .placeholder("~/.codex"),
            text(
                "shadowHomePath",
                "Shadow home path",
                "Account-specific Codex home. Keeps auth.json separate while sharing state from CODEX_HOME.",
            )
            .placeholder("~/.codex-t3/personal"),
            text(
                "launchArgs",
                "Launch arguments",
                "Additional CLI arguments passed to codex app-server on session start.",
            ),
        ],
        environment_fields: &[],
        has_default_instance: true,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &["codex-acp"],
    },
    Driver {
        kind: "claudeAgent",
        label: "Claude",
        fields: &[
            text(
                "binaryPath",
                "Binary path",
                "Path to the Claude binary used by this instance.",
            )
            .placeholder("claude"),
            text(
                "homePath",
                "CLAUDE_CONFIG_DIR path",
                "Custom Claude home and config directory. Keeps .claude.json and .claude separate.",
            )
            .placeholder("~/.claude"),
            Field {
                accepts: Some(auto_compact_window),
                ..text(
                    "autoCompactWindow",
                    "Auto-compact after",
                    "Compact after 100,000 to 1,000,000 tokens. Leave empty to use Claude's default.",
                )
                .placeholder("e.g. 300000")
            },
            Field {
                control: Control::Select,
                options: &[
                    ("default", "Use default"),
                    ("onReturn", "When you return"),
                    ("beforeCacheExpires", "Before the cache expires (beta)"),
                    ("off", "Never"),
                ],
                ..text(
                    "idleCompaction",
                    "Compact idle threads",
                    "When to compact an idle thread over 200,000 tokens: after you return, just before its prompt cache expires, or never. Overrides the default in Providers > Advanced.",
                )
            },
            text(
                "launchArgs",
                "Launch arguments",
                "Additional CLI arguments passed on session start.",
            )
            .placeholder("e.g. --chrome"),
        ],
        environment_fields: &[],
        has_default_instance: true,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &["claude-acp"],
    },
    Driver {
        kind: "cursor",
        label: "Cursor",
        fields: &[],
        environment_fields: &[EnvField {
            name: "CURSOR_API_KEY",
            label: "Cursor API key",
            description: "Optional. Overrides browser sign-in for this provider.",
            placeholder: "Paste API key",
        }],
        has_default_instance: true,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &["cursor"],
    },
    Driver {
        kind: "grok",
        label: "Grok",
        fields: &[
            text("binaryPath", "Binary path", "Path to the Grok CLI binary.").placeholder("grok"),
        ],
        environment_fields: &[],
        has_default_instance: true,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &["grok-build"],
    },
    Driver {
        kind: "fx",
        label: "fx",
        fields: &[text(
            "binaryPath",
            "Binary path",
            "Path to the fx binary. All fx instances on this machine share its fx login.",
        )
        .placeholder("fx")],
        environment_fields: &[],
        has_default_instance: true,
        badge: None,
        featured: false,
        acp_registry_agent_ids: &[],
    },
    Driver {
        kind: "opencode",
        label: "OpenCode",
        fields: &[
            text("binaryPath", "Binary path", "Path to the OpenCode binary.")
                .placeholder("opencode"),
            text(
                "serverUrl",
                "Server URL",
                "Leave blank to let T3 Code spawn the server when needed.",
            )
            .placeholder("http://127.0.0.1:4096"),
            Field {
                control: Control::Password,
                secret: true,
                accepts_reference: true,
                ..text(
                    "serverPassword",
                    "Server password",
                    "Stored separately on the host.",
                )
                .placeholder("Optional")
            },
        ],
        environment_fields: &[],
        has_default_instance: true,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &["opencode", "opencode-v2"],
    },
    Driver {
        kind: "antigravity",
        label: "Antigravity",
        fields: &[
            Field {
                control: Control::Select,
                options: ANTIGRAVITY_AUTH_METHODS,
                ..text(
                    "authMethod",
                    "Sign-in method",
                    "Google account and Gemini Enterprise use your existing plan. Gemini API key and Agent Platform charge per use to your key or Google Cloud project.",
                )
            },
            Field {
                control: Control::Password,
                secret: true,
                accepts_reference: true,
                visible_when: Some(("authMethod", &["gemini-api-key", "agent-platform"])),
                ..text(
                    "apiKey",
                    "API key",
                    "Gemini or Vertex AI express key. Stored separately on the host.",
                )
                .placeholder("Optional")
            },
            Field {
                visible_when: ANTIGRAVITY_GCP,
                ..text(
                    "gcpProject",
                    "GCP project",
                    "Required for Gemini Enterprise. Agent Platform uses it when no API key is set.",
                )
                .placeholder("my-project-id")
            },
            Field {
                visible_when: ANTIGRAVITY_GCP,
                ..text(
                    "gcpLocation",
                    "GCP location",
                    "Region for Gemini Enterprise or Agent Platform.",
                )
                .placeholder("us-central1")
            },
            text(
                "binaryPath",
                "Binary path",
                "Custom ACP executable. Leave empty to select automatically.",
            )
            .placeholder("Automatic")
            .persist(),
        ],
        environment_fields: &[],
        has_default_instance: true,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &["antigravity-acp"],
    },
    Driver {
        kind: "kiro",
        label: "Kiro",
        fields: &[
            text("binaryPath", "Binary path", "Path to the Kiro CLI binary.")
                .placeholder("kiro-cli"),
        ],
        environment_fields: &[EnvField {
            name: "KIRO_API_KEY",
            label: "Kiro API key",
            description: "Optional. Signs in without `kiro-cli login` (Kiro Pro and above).",
            placeholder: "Paste API key",
        }],
        has_default_instance: true,
        badge: Some("Early Access"),
        featured: false,
        acp_registry_agent_ids: &[],
    },
    Driver {
        kind: "muse",
        label: "Muse Code",
        fields: &[text(
            "binaryPath",
            "Binary path",
            "Path to the Muse Code binary on this environment. Sign in with muse login on that host.",
        )
        .placeholder("muse")],
        environment_fields: &[],
        has_default_instance: true,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &[],
    },
    Driver {
        kind: "pi",
        label: "Pi",
        fields: &[
            text("binaryPath", "Binary path", "Path to the Pi coding agent binary.")
                .placeholder("pi"),
            text(
                "launchArgs",
                "Launch arguments",
                "Additional CLI arguments passed to pi --mode rpc on session start.",
            ),
        ],
        environment_fields: &[],
        has_default_instance: true,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &["pi-acp"],
    },
    Driver {
        kind: "acpRegistry",
        label: "ACP Registry",
        fields: &[
            Field {
                control: Control::Select,
                options: &[("registry", "ACP Registry"), ("local", "Local command")],
                description: None,
                ..text("source", "ACP source", "")
            },
            text(
                "agentId",
                "Registry agent ID",
                "Agent identifier from the official ACP Registry, for example 'devin'.",
            )
            .placeholder("devin")
            .persist(),
            text(
                "commandPath",
                "Executable override",
                "Executable on this environment. For registry agents, this overrides the distribution executable while keeping its arguments and environment.",
            )
            .placeholder("Registry default"),
            text(
                "authMethodId",
                "Authentication method",
                "Optional ACP authentication method ID. By default, the first agent-managed method is selected.",
            )
            .placeholder("auto"),
        ],
        environment_fields: &[],
        has_default_instance: false,
        badge: None,
        featured: true,
        acp_registry_agent_ids: &[],
    },
];

pub fn driver(kind: &str) -> Option<&'static Driver> {
    DRIVERS.iter().find(|d| d.kind == kind)
}

/// `instance.displayName?.trim() || driver label || driver`.
pub fn instance_name(instance: &Value) -> String {
    let driver_kind = str_field(instance, "driver").unwrap_or_default();
    str_field(instance, "displayName")
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .or_else(|| driver(driver_kind).map(|d| d.label.to_owned()))
        .unwrap_or_else(|| driver_kind.to_owned())
}

/// `DEFAULT_DISABLED_PROVIDER_DRIVERS`: each driver's `enabled` decoding default.
fn default_enabled(driver: &str) -> bool {
    !matches!(
        driver,
        "cursor" | "grok" | "fx" | "kiro" | "muse" | "pi" | "opencode" | "antigravity"
    )
}

/// `resolveProviderInstanceEnabled`.
pub fn instance_enabled(instance: &Value) -> bool {
    let explicit = instance.get("enabled").and_then(Value::as_bool);
    let configured = instance
        .get("config")
        .filter(|c| c.is_object())
        .and_then(|c| c.get("enabled"))
        .and_then(Value::as_bool);
    if explicit == Some(false) || configured == Some(false) {
        return false;
    }
    explicit
        .or(configured)
        .unwrap_or_else(|| default_enabled(str_field(instance, "driver").unwrap_or_default()))
}

/// A config string, trimmed, or `None` when empty (`readConfigString`).
pub fn config_string<'a>(config: Option<&'a Value>, key: &str) -> Option<&'a str> {
    config
        .and_then(|c| c.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// `readProviderConfigString`: the raw string, or empty.
pub fn raw_string<'a>(config: Option<&'a Value>, key: &str) -> &'a str {
    config
        .and_then(|c| c.get(key))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// `readSelectValue`: an unset select shows, and acts as, its first option.
pub fn select_value(config: Option<&Value>, field: &Field) -> String {
    let value = raw_string(config, field.key);
    if value.is_empty() {
        field
            .options
            .first()
            .map(|(v, _)| (*v).to_owned())
            .unwrap_or_default()
    } else {
        value.to_owned()
    }
}

fn has_configured_value(config: Option<&Value>, key: &str) -> bool {
    match config.and_then(|c| c.get(key)) {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `deriveProviderSettingsFields`: without a config, every field; with one, `visibleWhen`
/// fields only while their controller allows them or they hold a leftover value.
pub fn fields(driver: &Driver, config: Option<&Value>) -> Vec<Field> {
    let local_acp = driver.kind == "acpRegistry"
        && config.is_some()
        && raw_string(config, "source") == "local";
    driver
        .fields
        .iter()
        .filter(|field| {
            let Some((controller, values)) = field.visible_when else {
                return true;
            };
            let Some(config) = config else { return true };
            if has_configured_value(Some(config), field.key) {
                return true;
            }
            let controller = driver.fields.iter().find(|f| f.key == controller);
            let current = controller
                .map(|c| select_value(Some(config), c))
                .unwrap_or_default();
            values.contains(&current.as_str())
        })
        .filter(|field| !local_acp || field.key == "source" || field.key == "commandPath")
        .map(|field| {
            if local_acp && field.key == "commandPath" {
                Field {
                    label: "Executable",
                    description: Some("Executable name or path on this environment."),
                    placeholder: Some("e.g. dsh"),
                    ..*field
                }
            } else {
                *field
            }
        })
        .collect()
}

/// `nextProviderConfigWithFieldValue` for text and select values; `None` clears the config.
pub fn config_with_text(config: Option<&Value>, field: &Field, value: &str) -> Option<Value> {
    let mut base = config
        .filter(|c| c.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let map = base.as_object_mut()?;
    if !field.persist_empty && value.trim().is_empty() {
        map.remove(field.key);
    } else if field.accepts.is_none_or(|accepts| accepts(value)) {
        map.insert(field.key.into(), json!(value));
    }
    (!map.is_empty()).then_some(base)
}

/// `nextProviderConfigWithFieldValue` for a secret provider reference.
pub fn config_with_reference(config: Option<&Value>, field: &Field, reference: Value) -> Value {
    let mut base = config
        .filter(|c| c.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    base[field.key] = reference;
    base
}

/// The instance with its `config` replaced, or removed when `None`.
pub fn with_config(instance: &Value, config: Option<Value>) -> Value {
    let mut next = instance.clone();
    if let Some(map) = next.as_object_mut() {
        match config {
            Some(config) => {
                map.insert("config".into(), config);
            }
            None => {
                map.remove("config");
            }
        }
    }
    next
}

/// `normalizeProviderAccentColor`.
pub fn normalize_accent(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    (trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed[1..].chars().all(|c| c.is_ascii_hexdigit()))
    .then(|| trimmed.to_owned())
}

/// `providerAccentForegroundColor`: black or white, whichever contrasts more.
pub fn accent_foreground(accent: &str) -> &'static str {
    let channel = |offset: usize| {
        let value = u8::from_str_radix(&accent[offset..offset + 2], 16).unwrap_or(0) as f64 / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5);
    if (luminance + 0.05) / 0.05 >= 1.05 / (luminance + 0.05) {
        "#000000"
    } else {
        "#ffffff"
    }
}

/// `providerInstanceInitials`.
pub fn initials(label: &str) -> String {
    let to_words = |text: &str| -> Vec<String> {
        text.split_whitespace()
            .map(|w| w.trim_matches(['\'', '’']).to_owned())
            .filter(|w| !w.is_empty())
            .collect()
    };
    let spaced: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_punctuation() && c != '\'' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut words = to_words(&spaced);
    if words.len() == 1 {
        let mut split = String::new();
        let mut previous_lower = false;
        for c in words[0].chars() {
            if previous_lower && c.is_uppercase() {
                split.push(' ');
            }
            previous_lower = c.is_lowercase();
            split.push(c);
        }
        words = to_words(&split);
    }
    match words.as_slice() {
        [] => String::new(),
        [word] => word.chars().take(2).collect::<String>().to_uppercase(),
        words => words
            .iter()
            .take(2)
            .filter_map(|w| w.chars().next())
            .collect::<String>()
            .to_uppercase(),
    }
}

/// `providerAuthLabel`.
pub fn auth_label(auth: Option<&Value>) -> Option<String> {
    let auth = auth?;
    if str_field(auth, "type") == Some("customEndpoint") {
        return Some(t("Custom API endpoint"));
    }
    str_field(auth, "label")
        .or(str_field(auth, "type"))
        .map(str::to_owned)
}

/// `isAntigravitySignInUnchecked`.
fn antigravity_unchecked(provider: &Value) -> bool {
    let auth_type = provider.pointer("/auth/type").and_then(Value::as_str);
    str_field(provider, "driver") == Some("antigravity")
        && provider.get("installed").and_then(Value::as_bool) != Some(false)
        && str_field(provider, "status") == Some("warning")
        && provider.pointer("/auth/status").and_then(Value::as_str) == Some("unknown")
        && matches!(auth_type, None | Some("oauth-personal" | "oauth-business"))
}

/// `getProviderStatusKey`.
pub fn status_key(provider: Option<&Value>) -> &'static str {
    let Some(provider) = provider else {
        return "warning";
    };
    if provider.get("enabled").and_then(Value::as_bool) == Some(false) {
        return "disabled";
    }
    if antigravity_unchecked(provider) {
        return "neutral";
    }
    match str_field(provider, "status") {
        Some("ready") => "ready",
        Some("error") => "error",
        Some("disabled") => "disabled",
        _ => "warning",
    }
}

pub struct Summary {
    pub headline: String,
    pub detail: Option<String>,
}

fn message(provider: &Value) -> Option<String> {
    str_field(provider, "message").map(str::to_owned)
}

/// `getProviderSummary`.
pub fn summary(provider: Option<&Value>) -> Summary {
    let Some(provider) = provider else {
        return Summary {
            headline: t("Checking provider status"),
            detail: Some(t("Waiting for the server to report installation and authentication details.")),
        };
    };
    let auth = provider.get("auth");
    let auth_status = auth.and_then(|a| str_field(a, "status"));
    if provider.get("enabled").and_then(Value::as_bool) == Some(false)
        || str_field(provider, "status") == Some("disabled")
    {
        return Summary {
            headline: t_ctx("Disabled", "provider status"),
            detail: Some(message(provider).unwrap_or_else(|| {
                t("This provider is installed but disabled for new sessions in T3 Code.")
            })),
        };
    }
    if provider.get("installed").and_then(Value::as_bool) == Some(false) {
        return Summary {
            headline: t_ctx("Not found", "provider status, CLI is missing"),
            detail: Some(message(provider).unwrap_or_else(|| t("CLI not detected on PATH."))),
        };
    }
    if auth_status == Some("unauthenticated") {
        return Summary {
            headline: match auth_label(auth) {
                Some(label) => t_with("Not authenticated · {method}", &[("method", &label)]),
                None => t("Not authenticated"),
            },
            detail: message(provider),
        };
    }
    if antigravity_unchecked(provider) {
        return Summary {
            headline: t("Installed · Sign-in not checked"),
            detail: message(provider),
        };
    }
    match str_field(provider, "status") {
        Some("warning") => {
            return Summary {
                headline: t("Needs attention"),
                detail: Some(message(provider).unwrap_or_else(|| {
                    t("The provider is installed, but the server could not fully verify it.")
                })),
            };
        }
        Some("error") => {
            return Summary {
                headline: t_ctx("Unavailable", "provider status"),
                detail: Some(message(provider).unwrap_or_else(|| t("The provider failed its startup checks."))),
            };
        }
        _ => {}
    }
    if auth_status == Some("authenticated") {
        return Summary {
            headline: match auth_label(auth) {
                Some(label) => t_with("Authenticated · {method}", &[("method", &label)]),
                None => t("Authenticated"),
            },
            detail: message(provider),
        };
    }
    Summary {
        headline: t_ctx("Available", "provider status"),
        detail: message(provider),
    }
}

/// `getProviderVersionLabel`.
pub fn version_label(version: Option<&str>) -> Option<String> {
    let version = version.filter(|v| !v.is_empty())?;
    if let Some(rest) = version.strip_prefix("agy_acp_server_") {
        let mut parts = rest.splitn(3, '_');
        let date = parts.next().unwrap_or_default();
        let build = parts.next();
        let candidate = parts.next();
        if date.len() == 8
            && date.chars().all(|c| c.is_ascii_digit())
            && build.is_some_and(|b| !b.is_empty() && b.chars().all(|c| c.is_ascii_digit()))
            && candidate.is_none_or(|c| c.chars().all(|c| c.is_alphanumeric() || c == '_'))
        {
            let mut label = format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]);
            if let Some(candidate) = candidate.filter(|c| !c.is_empty()) {
                label.push(' ');
                label.push_str(candidate);
            }
            return Some(label);
        }
    }
    Some(if version.starts_with(|c: char| c.is_ascii_digit()) {
        format!("v{version}")
    } else {
        version.to_owned()
    })
}

/// `getProviderVersionAdvisoryPresentation`.
#[derive(Clone, Debug)]
pub struct Advisory {
    pub title: String,
    pub detail: String,
    pub update_command: Option<String>,
    pub strong: bool,
    pub target_version: Option<String>,
}

pub fn version_advisory(provider: &Value, show_compatibility: bool) -> Option<Advisory> {
    let advisory = provider.get("versionAdvisory").filter(|a| a.is_object());
    let compatibility = provider
        .get("compatibilityAdvisory")
        .filter(|a| a.is_object());
    let latest_incompatible = compatibility
        .and_then(|c| str_field(c, "latestVersionStatus"))
        .is_some_and(|s| s == "broken" || s == "unsupported");
    if show_compatibility
        && let Some(compatibility) = compatibility
        && let Some(status @ ("graceful" | "unsupported" | "broken")) =
            str_field(compatibility, "status")
    {
        let target = str_field(compatibility, "recommendedVersion").map(str::to_owned);
        let recommendation = version_label(target.as_deref())
            .or_else(|| str_field(compatibility, "recommendedRange").map(str::to_owned));
        let already_latest = advisory.and_then(|a| str_field(a, "status")) == Some("current");
        return Some(Advisory {
            title: match status {
                "graceful" => t("Limited support"),
                "unsupported" => t("Unsupported version"),
                _ => t("Known broken version"),
            },
            detail: str_field(compatibility, "message")
                .map(str::to_owned)
                .unwrap_or_else(|| match recommendation {
                    Some(version) => t_with("Use {version} for full support.", &[("version", &version)]),
                    None => t("Update for full support."),
                }),
            update_command: if target.is_some() || latest_incompatible || already_latest {
                None
            } else {
                advisory
                    .and_then(|a| str_field(a, "updateCommand"))
                    .map(str::to_owned)
            },
            strong: status != "graceful",
            target_version: target,
        });
    }
    let advisory = advisory?;
    if matches!(str_field(advisory, "status"), None | Some("current" | "unknown"))
        || latest_incompatible
    {
        return None;
    }
    let version = version_label(str_field(advisory, "latestVersion"));
    Some(Advisory {
        title: t("Update available"),
        detail: str_field(advisory, "message")
            .map(str::to_owned)
            .unwrap_or_else(|| match version {
                Some(version) => t_with("Update available: install {version}.", &[("version", &version)]),
                None => t("Update available: install the latest provider version."),
            }),
        update_command: str_field(advisory, "updateCommand").map(str::to_owned),
        strong: false,
        target_version: None,
    })
}

/// `getProviderReinstallCommand`: npm installed a launcher without its platform package.
pub fn reinstall_command(provider: &Value) -> Option<String> {
    let advisory = provider.get("versionAdvisory");
    let latest = provider
        .pointer("/compatibilityAdvisory/latestVersionStatus")
        .and_then(Value::as_str);
    let ok = provider.get("installed").and_then(Value::as_bool) != Some(false)
        && str_field(provider, "status") == Some("error")
        && str_field(provider, "version").is_none()
        && str_field(provider, "message").is_some_and(|m| m.contains("Missing optional dependency"))
        && !matches!(latest, Some("broken" | "unsupported"))
        && advisory
            .and_then(|a| a.get("canUpdate"))
            .and_then(Value::as_bool)
            == Some(true);
    ok.then(|| advisory.and_then(|a| str_field(a, "updateCommand")))
        .flatten()
        .map(str::to_owned)
}

/// `isProviderSettingsUpdateCandidate`: the server can run this provider's update.
pub fn update_candidate(provider: &Value) -> bool {
    let advisory = provider.get("versionAdvisory");
    let latest = provider
        .pointer("/compatibilityAdvisory/latestVersionStatus")
        .and_then(Value::as_str);
    provider.get("enabled").and_then(Value::as_bool) != Some(false)
        && !matches!(latest, Some("broken" | "unsupported"))
        && advisory.and_then(|a| str_field(a, "status")) == Some("behind_latest")
        && advisory
            .and_then(|a| a.get("canUpdate"))
            .and_then(Value::as_bool)
            == Some(true)
        && advisory.and_then(|a| str_field(a, "updateCommand")).is_some()
}

/// `isProviderUpdateActive`.
pub fn update_active(provider: &Value) -> bool {
    matches!(
        provider.pointer("/updateState/status").and_then(Value::as_str),
        Some("queued" | "running")
    )
}

/// `getProviderRestartNotice`: an update installed while an older version still runs.
pub fn restart_notice(provider: &Value) -> Option<String> {
    let installed = str_field(provider, "installedVersion")?;
    let version = str_field(provider, "version")?;
    (provider.pointer("/updateState/status").and_then(Value::as_str) == Some("succeeded")
        && installed != version)
        .then(|| provider.pointer("/updateState/message").and_then(Value::as_str))
        .flatten()
        .map(str::to_owned)
}

/// The usage readers (`PROVIDER_PRESENTATION` in `usage/usageProviders.ts`).
pub fn reads_usage(driver: &str) -> bool {
    matches!(
        driver,
        "codex" | "claudeAgent" | "grok" | "cursor" | "opencode" | "antigravity" | "pi" | "muse"
    )
}

/// `UsageAccessReads`.
pub fn usage_access_reads(driver: &str) -> String {
    match driver {
        "claudeAgent" => t_jsx(
            "Reads its session history, and its sign-in to match limits to your account and ask Anthropic for your reset credits.",
        ),
        "grok" => t_jsx("Reads its session history, and its sign-in to ask xAI for your credits."),
        "opencode" => t_jsx("Reads its usage database, and its Go key to ask OpenCode for your Go limits."),
        "antigravity" => t_jsx("Reads its conversation history."),
        "cursor" => t_jsx("Asks Cursor for your account's usage, using the API key you gave T3 Code."),
        _ => t_jsx("Reads its session history."),
    }
}

/// `redactedPlaceholder`: the same letters for the same email, keeping its punctuation.
pub fn redacted(value: &str) -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut state: u32 = 0x811c9dc5;
    for unit in value.encode_utf16() {
        state ^= unit as u32;
        state = state.wrapping_mul(0x01000193);
    }
    let mut next = || {
        state = (state ^ (state >> 13)).wrapping_mul(0x85ebca6b);
        state = (state ^ (state >> 16)).wrapping_mul(0xc2b2ae35);
        let signed = state as i32;
        ALPHABET[(signed.unsigned_abs() as usize) % ALPHABET.len()] as char
    };
    value
        .chars()
        .map(|c| match c {
            '@' | '.' | '-' | '_' => c,
            _ => next(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_the_web() {
        assert_eq!(version_label(Some("1.2.3")).as_deref(), Some("v1.2.3"));
        assert_eq!(
            version_label(Some("agy_acp_server_20261104_123_rc1")).as_deref(),
            Some("2026-11-04 rc1")
        );
        assert_eq!(initials("Codex (hub)"), "CH");
        assert_eq!(initials("ClaudeProx"), "CP");
        assert_eq!(initials("Codex"), "CO");
        assert_eq!(accent_foreground("#ffff00"), "#000000");
        assert_eq!(accent_foreground("#2563eb"), "#ffffff");
    }

    #[test]
    fn fields_hide_until_their_controller_allows_them() {
        let antigravity = driver("antigravity").unwrap();
        let keys = |config: Value| -> Vec<&str> {
            fields(antigravity, Some(&config))
                .iter()
                .map(|f| f.key)
                .collect()
        };
        assert_eq!(keys(json!({})), ["authMethod", "binaryPath"]);
        assert_eq!(
            keys(json!({"authMethod": "agent-platform"})),
            ["authMethod", "apiKey", "gcpProject", "gcpLocation", "binaryPath"]
        );
        assert_eq!(
            keys(json!({"gcpProject": "left"})),
            ["authMethod", "gcpProject", "binaryPath"]
        );
        let acp = driver("acpRegistry").unwrap();
        let local = fields(acp, Some(&json!({"source": "local"})));
        assert_eq!(local.len(), 2);
        assert_eq!(local[1].label, "Executable");
    }

    #[test]
    fn config_edits_drop_empty_values() {
        let claude = driver("claudeAgent").unwrap();
        let window = claude
            .fields
            .iter()
            .find(|f| f.key == "autoCompactWindow")
            .unwrap();
        assert_eq!(
            config_with_text(Some(&json!({"autoCompactWindow": "300000"})), window, ""),
            None
        );
        assert_eq!(
            config_with_text(None, window, "12"),
            None,
            "a value the schema rejects is not stored"
        );
        assert_eq!(
            config_with_text(None, window, "300000"),
            Some(json!({"autoCompactWindow": "300000"}))
        );
    }
}
