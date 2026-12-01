//! `/usage-limits` in the composer: `collectProviderUsageLimits`, `hasProviderUsageLimits` and
//! their helpers from `packages/shared/src/usageLimits.ts`, over the server config's providers
//! and `usageLimitSources`.

use crate::i18n::t;
use super::config::Provider;
use super::{str_field, timestamp_ms};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// `USAGE_LIMITS_COMMAND.name`.
pub const COMMAND: &str = "usage-limits";

/// `isUsageLimitsCommand`.
pub fn is_command(prompt: &str) -> bool {
    prompt.trim().to_lowercase() == "/usage-limits"
}

/// One account row of a `UsageLimitsReport`.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: String,
    pub driver: String,
    pub label: String,
    pub plan: Option<String>,
    pub instance_id: Option<String>,
    pub display_name: Option<String>,
    pub accent_color: Option<String>,
    /// `ServerProviderUsageLimits`.
    pub limits: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub created_ms: i64,
    pub accounts: Vec<Account>,
    pub notices: Vec<String>,
}

fn text(value: &Value, key: &str) -> Option<String> {
    str_field(value, key)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn checked_ms(limits: &Value) -> i64 {
    timestamp_ms(str_field(limits, "checkedAt")).unwrap_or(i64::MIN)
}

/// `providersWithLimits`.
fn providers_with_limits(providers: &[Provider]) -> impl Iterator<Item = &Provider> {
    providers.iter().filter(|p| {
        p.enabled && p.installed && p.is_available && p.raw.get("usageLimits").is_some()
    })
}

/// The `limitsNotice` of `usageLimits.ts` (no usage-access line), which picks the usable report.
fn unusable(limits: &Value) -> bool {
    matches!(
        limits.pointer("/unavailable/reason").and_then(Value::as_str),
        Some("unsupported" | "probeFailed")
    ) || array(limits, "windows").is_empty()
}

/// `limitsNotice` from `usageLimitsCopy.ts`: what an account shows instead of its bars.
pub fn limits_notice(limits: &Value) -> Option<String> {
    if limits.get("needsUsageAccess").and_then(Value::as_bool) == Some(true) {
        return Some(t("Allow usage access to show this agent's limits."));
    }
    let message = limits
        .pointer("/unavailable/message")
        .and_then(Value::as_str)
        .map(str::to_owned);
    match limits.pointer("/unavailable/reason").and_then(Value::as_str) {
        Some("unsupported") => {
            Some(message.unwrap_or_else(|| t("This account has no subscription limits.")))
        }
        Some("probeFailed") => Some(message.unwrap_or_else(|| t("Could not read limits."))),
        _ if array(limits, "windows").is_empty() => Some(t("No limits reported.")),
        _ => None,
    }
}

/// `AccountReport`: a login as the account-key resolver reads it.
struct Login<'a> {
    driver: &'a str,
    email: Option<String>,
    workspace: Option<String>,
    limits: Option<&'a Value>,
}

fn native_login(provider: &Provider) -> Login<'_> {
    Login {
        driver: &provider.driver,
        email: provider.raw.get("auth").and_then(|a| text(a, "email")),
        workspace: provider.raw.get("auth").and_then(|a| text(a, "workspaceId")),
        limits: provider.raw.get("usageLimits"),
    }
}

fn hub_login(account: &Value) -> Login<'_> {
    Login {
        driver: str_field(account, "driver").unwrap_or(""),
        email: text(account, "email"),
        workspace: text(account, "workspaceId"),
        limits: account.get("usageLimits"),
    }
}

/// `accountKey`.
fn account_key(login: &Login) -> Option<String> {
    if let Some(email) = login.email.as_deref().map(str::to_lowercase) {
        return Some(format!("{}:{email}", login.driver));
    }
    login
        .limits
        .and_then(|l| text(l, "credentialFingerprint"))
        .map(|f| format!("{}:credential:{f}", login.driver))
}

/// `accountKeyResolver`: a login without a workspace takes the one workspace its account has.
struct Keys(HashMap<String, HashSet<String>>);

impl Keys {
    fn new<'a>(logins: impl IntoIterator<Item = Login<'a>>) -> Self {
        let mut workspaces: HashMap<String, HashSet<String>> = HashMap::new();
        for login in logins {
            if let (Some(key), Some(workspace)) = (account_key(&login), login.workspace.clone()) {
                workspaces.entry(key).or_default().insert(workspace);
            }
        }
        Self(workspaces)
    }

    fn resolve(&self, login: &Login) -> Option<String> {
        let key = account_key(login)?;
        if let Some(workspace) = &login.workspace {
            return Some(format!("{key}:{workspace}"));
        }
        match self.0.get(&key) {
            None => Some(key),
            Some(known) if known.len() == 1 => {
                Some(format!("{key}:{}", known.iter().next().unwrap()))
            }
            Some(_) => None,
        }
    }
}

fn accounts(source: &Value) -> &[Value] {
    array(source, "accounts")
}

/// `unreadableHub`: a hub that could not be read may route any driver.
fn unreadable_hub(source: &Value) -> bool {
    str_field(source, "kind") == Some("cliproxy")
        && source.get("error").is_some()
        && accounts(source).is_empty()
}

/// `hasProviderUsageLimits`.
pub fn has_provider_usage_limits(driver: &str, providers: &[Provider], sources: &[Value]) -> bool {
    providers_with_limits(providers).any(|p| p.driver == driver)
        || sources.iter().any(|source| {
            accounts(source)
                .iter()
                .any(|a| str_field(a, "driver") == Some(driver))
                || unreadable_hub(source)
        })
}

/// `instanceHubs`: the hubs whose address is the instance's endpoint.
fn instance_hubs<'a>(provider: &Provider, sources: &'a [Value]) -> Vec<&'a Value> {
    let Some(endpoint) = provider.raw.pointer("/auth/endpoint").and_then(Value::as_str) else {
        return Vec::new();
    };
    sources
        .iter()
        .filter(|s| str_field(s, "origin") == Some(endpoint))
        .collect()
}

fn models(account: &Value) -> Option<Vec<&str>> {
    account
        .get("models")
        .and_then(Value::as_array)
        .map(|m| m.iter().filter_map(Value::as_str).collect())
}

/// `hubRoutes`: the hub accounts that serve a model.
fn hub_routes<'a>(
    sources: &[&'a Value],
    driver: &str,
    model: Option<&str>,
) -> impl Fn(&Value) -> bool + 'a {
    let strip_suffix = |s: &str, open: char| -> String {
        if s.ends_with(')')
            && let Some(at) = s.rfind(open)
        {
            return s[..at].to_owned();
        }
        s.to_owned()
    };
    let full = model.map(|m| {
        let lower = m.to_lowercase();
        if lower.ends_with("[1m]") {
            m[..m.len() - 4].to_owned()
        } else {
            m.to_owned()
        }
    });
    let base = full.as_deref().map(|f| strip_suffix(f, '('));
    let lists = |id: Option<&str>| {
        sources.iter().any(|s| {
            accounts(s)
                .iter()
                .any(|a| models(a).is_some_and(|m| m.contains(&id.unwrap_or(""))))
        })
    };
    let slug = if lists(base.as_deref()) { base } else { full };
    let listed = {
        let slug = slug.clone();
        move |account: &Value| {
            slug.as_deref()
                .is_some_and(|s| models(account).is_some_and(|m| m.contains(&s)))
        }
    };
    let serving: HashSet<String> = sources
        .iter()
        .flat_map(|s| accounts(s).iter())
        .filter(|a| listed(a))
        .filter_map(|a| str_field(a, "driver").map(str::to_owned))
        .collect();
    let driver = driver.to_owned();
    move |account: &Value| {
        let account_driver = str_field(account, "driver").unwrap_or("");
        if serving.is_empty() {
            return account_driver == driver && models(account).is_none_or(|m| !m.is_empty());
        }
        match models(account) {
            Some(_) => listed(account),
            None => serving.contains(account_driver) || account_driver == driver,
        }
    }
}

/// `collectProviderUsageLimits`: the selected instance's accounts and their limits, or `None`
/// when no report covers its driver.
pub fn collect(
    instance_id: &str,
    providers: &[Provider],
    sources: &[Value],
    now_ms: i64,
    model: Option<&str>,
) -> Option<Report> {
    let selected = providers.iter().find(|p| p.instance_id == instance_id)?;
    let hubs = instance_hubs(selected, sources);
    let hub_route = (!hubs.is_empty()).then(|| hub_routes(&hubs, &selected.driver, model));
    let routes = |account: &Value| match &hub_route {
        Some(route) => route(account),
        None => str_field(account, "driver") == Some(selected.driver.as_str()),
    };
    let shown_hubs: Vec<&Value> = if hubs.is_empty() {
        sources.iter().collect()
    } else {
        hubs.clone()
    };
    let mut drivers: HashSet<String> = shown_hubs
        .iter()
        .flat_map(|s| accounts(s).iter())
        .filter(|a| routes(a))
        .filter_map(|a| str_field(a, "driver").map(str::to_owned))
        .collect();
    if drivers.is_empty() {
        drivers.insert(selected.driver.clone());
    }
    if !drivers
        .iter()
        .any(|d| has_provider_usage_limits(d, providers, sources))
    {
        return None;
    }
    let keys = Keys::new(
        providers
            .iter()
            .filter(|p| p.enabled)
            .map(native_login)
            .chain(sources.iter().flat_map(|s| accounts(s).iter()).map(hub_login)),
    );
    let routed_keys: Option<HashSet<String>> = (!hubs.is_empty()).then(|| {
        hubs.iter()
            .flat_map(|s| accounts(s).iter())
            .filter(|a| routes(a))
            .filter_map(|a| keys.resolve(&hub_login(a)))
            .collect()
    });
    // Per account, the provider whose usage shows and the one whose reset credits do.
    let mut native: Vec<(String, &Provider, Option<&Provider>)> = Vec::new();
    for provider in providers_with_limits(providers) {
        if !drivers.contains(&provider.driver) {
            continue;
        }
        let limits = &provider.raw["usageLimits"];
        let account_key = keys.resolve(&native_login(provider));
        if let Some(routed) = &routed_keys
            && account_key.as_ref().is_none_or(|k| !routed.contains(k))
        {
            continue;
        }
        let key = account_key.unwrap_or_else(|| format!("instance:{}", provider.instance_id));
        let has_credits = limits.get("resetCredits").is_some();
        match native.iter_mut().find(|(k, ..)| *k == key) {
            None => native.push((key, provider, has_credits.then_some(provider))),
            Some((_, usage, credits)) => {
                let previous = &usage.raw["usageLimits"];
                let (usable, previous_usable) = (!unusable(limits), !unusable(previous));
                if (usable && !previous_usable)
                    || (usable == previous_usable && checked_ms(limits) > checked_ms(previous))
                {
                    *usage = provider;
                }
                if has_credits
                    && credits.is_none_or(|c| checked_ms(limits) > checked_ms(&c.raw["usageLimits"]))
                {
                    *credits = Some(provider);
                }
            }
        }
    }
    let native_keys: HashSet<String> = native
        .iter()
        .filter_map(|(_, provider, _)| {
            let limits = &provider.raw["usageLimits"];
            let key = keys.resolve(&native_login(provider))?;
            (!array(limits, "windows").is_empty() && limits.get("unavailable").is_none())
                .then_some(key)
        })
        .collect();
    let mut report = Report {
        created_ms: now_ms,
        accounts: Vec::new(),
        notices: Vec::new(),
    };
    for (_, provider, credits) in &native {
        let key = keys.resolve(&native_login(provider));
        // A hub this instance reaches may show newer reset credits for the same login.
        let hub_credits = shown_hubs
            .iter()
            .flat_map(|s| accounts(s).iter())
            .filter(|a| {
                key.is_some()
                    && keys.resolve(&hub_login(a)) == key
                    && a.pointer("/usageLimits/resetCredits").is_some()
                    && limits_notice(&a["usageLimits"]).is_none()
            })
            .max_by_key(|a| checked_ms(&a["usageLimits"]));
        let mut limits = provider.raw["usageLimits"].clone();
        let shown_credits = match (hub_credits, credits) {
            (Some(hub), credits)
                if credits.is_none_or(|c| {
                    checked_ms(&hub["usageLimits"]) > checked_ms(&c.raw["usageLimits"])
                }) =>
            {
                hub.pointer("/usageLimits/resetCredits").cloned()
            }
            (_, Some(c)) => c.raw.pointer("/usageLimits/resetCredits").cloned(),
            _ => None,
        };
        if let (Some(credits), Some(object)) = (shown_credits, limits.as_object_mut()) {
            object.insert("resetCredits".into(), credits);
        }
        let display_name = text(&provider.raw, "displayName");
        report.accounts.push(Account {
            id: provider.instance_id.clone(),
            driver: provider.driver.clone(),
            label: format!(
                "{} [{}]",
                display_name.clone().unwrap_or_else(|| provider.driver.clone()),
                provider.instance_id
            ),
            plan: provider.raw.get("auth").and_then(|a| text(a, "label")),
            instance_id: Some(provider.instance_id.clone()),
            display_name,
            accent_color: text(&provider.raw, "accentColor"),
            limits,
        });
    }
    for source in &shown_hubs {
        let matching: Vec<&Value> = accounts(source).iter().filter(|a| routes(a)).collect();
        let source_label = str_field(source, "label").unwrap_or("");
        for account in &matching {
            if keys
                .resolve(&hub_login(account))
                .is_some_and(|k| native_keys.contains(&k))
            {
                continue;
            }
            let id = str_field(account, "id").unwrap_or("");
            let name = id
                .strip_suffix(".json")
                .or_else(|| id.strip_suffix(".JSON"))
                .unwrap_or(id);
            report.accounts.push(Account {
                id: format!("{}:{id}", str_field(source, "id").unwrap_or("")),
                driver: str_field(account, "driver").unwrap_or("").to_owned(),
                label: format!("{source_label} · {name}"),
                plan: text(account, "plan"),
                instance_id: None,
                display_name: None,
                accent_color: None,
                limits: account["usageLimits"].clone(),
            });
        }
        if let Some(error) = str_field(source, "error")
            && (!matching.is_empty() || accounts(source).is_empty())
        {
            report.notices.push(format!("{source_label}: {error}"));
        }
    }
    Some(report)
}

/// `accountLabel` (`ComposerUsageLimits.tsx`): the client, and the instance when it differs.
pub fn account_label(account: &Account) -> String {
    let Some(instance_id) = &account.instance_id else {
        return account.label.clone();
    };
    let driver = super::config::driver_label(&account.driver);
    let instance = account
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if *instance_id != account.driver {
                instance_id.clone()
            } else {
                String::new()
            }
        });
    if !instance.is_empty() && instance.to_lowercase() != driver.to_lowercase() {
        format!("{driver} · {instance}")
    } else {
        driver.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn provider(raw: Value) -> Provider {
        let mut config = crate::model::config::ServerConfig::default();
        config.apply(&json!({"type": "snapshot", "config": {"providers": [raw]}}));
        config.providers.remove(0)
    }

    fn limits(used: f64) -> Value {
        json!({"checkedAt": "2026-11-30T10:00:00Z", "windows": [
            {"id": "primary", "kind": "session", "label": "5h", "usedPercent": used}
        ]})
    }

    #[test]
    fn reads_the_command_like_the_web() {
        assert!(is_command("  /Usage-Limits "));
        assert!(!is_command("/usage-limits now"));
    }

    #[test]
    fn reports_the_selected_instance_and_its_driver_only() {
        let providers = vec![
            provider(json!({"instanceId": "codex", "driver": "codex", "status": "ready",
                "auth": {"email": "a@example.com", "label": "Pro"}, "usageLimits": limits(40.)})),
            provider(json!({"instanceId": "claudeAgent", "driver": "claudeAgent", "status": "ready",
                "usageLimits": limits(10.)})),
        ];
        assert!(has_provider_usage_limits("codex", &providers, &[]));
        assert!(!has_provider_usage_limits("cursor", &providers, &[]));
        let report = collect("codex", &providers, &[], 0, None).unwrap();
        assert_eq!(report.accounts.len(), 1);
        let account = &report.accounts[0];
        assert_eq!(account.plan.as_deref(), Some("Pro"));
        assert_eq!(account_label(account), "Codex");
        assert!(limits_notice(&account.limits).is_none());
        assert!(collect("missing", &providers, &[], 0, None).is_none());
    }

    #[test]
    fn a_provider_without_limits_has_no_report() {
        let providers = vec![provider(
            json!({"instanceId": "cursor", "driver": "cursor", "status": "ready"}),
        )];
        assert!(collect("cursor", &providers, &[], 0, None).is_none());
    }

    #[test]
    fn hub_accounts_join_and_failed_hubs_add_notices() {
        let providers = vec![provider(json!({"instanceId": "codex", "driver": "codex",
            "status": "ready", "auth": {"endpoint": "http://hub"}}))];
        let sources = vec![json!({"id": "s1", "kind": "cliproxy", "label": "Hub",
            "origin": "http://hub", "checkedAt": "2026-11-30T10:00:00Z", "error": "timed out",
            "accounts": [{"id": "me@example.com.json", "driver": "codex", "usageLimits": limits(20.)}]})];
        let report = collect("codex", &providers, &sources, 0, None).unwrap();
        assert_eq!(report.accounts.len(), 1);
        assert_eq!(report.accounts[0].label, "Hub · me@example.com");
        assert_eq!(account_label(&report.accounts[0]), "Hub · me@example.com");
        assert_eq!(report.notices, vec!["Hub: timed out".to_owned()]);
    }

    #[test]
    fn the_usable_newer_login_wins_per_account() {
        let providers = vec![
            provider(json!({"instanceId": "codex", "driver": "codex", "status": "ready",
                "auth": {"email": "a@example.com"},
                "usageLimits": {"checkedAt": "2026-11-30T11:00:00Z", "windows": [],
                    "unavailable": {"reason": "probeFailed"}}})),
            provider(json!({"instanceId": "codex-2", "driver": "codex", "status": "ready",
                "displayName": "Work", "auth": {"email": "A@example.com"}, "usageLimits": limits(5.)})),
        ];
        let report = collect("codex", &providers, &[], 0, None).unwrap();
        assert_eq!(report.accounts.len(), 1);
        assert_eq!(report.accounts[0].id, "codex-2");
        assert_eq!(account_label(&report.accounts[0]), "Codex · Work");
    }
}
