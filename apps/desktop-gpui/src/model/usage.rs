//! The Usage page's data: `packages/contracts/src/usage.ts` and `providerUsageLimits.ts`, merged
//! and formatted as `packages/shared/src/usageMerge.ts`, `usageFormat.ts`, `usageLimits.ts` and
//! the web's `components/usage/usage*.ts` do, for the one environment this client serves.

use super::config::Provider;
use crate::i18n::{t, t_with};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub const CONTRACT_VERSION: u64 = 6;
const MERGE_COMPATIBLE_SINCE: u64 = 4;
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// `UsagePagePreferences` (`t3code:usage-page-preferences:v1`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prefs {
    pub metric: String,
    pub window_days: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_providers: Option<Vec<String>>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            metric: "limits".into(),
            window_days: 30,
            hidden_providers: None,
        }
    }
}

impl Prefs {
    pub fn valid(self) -> Self {
        let ok = ["cost", "tokens", "limits"].contains(&self.metric.as_str())
            && [1, 7, 30, 90].contains(&self.window_days);
        if ok { self } else { Self::default() }
    }

    pub fn hidden(&self, provider: &str) -> bool {
        self.hidden_providers
            .iter()
            .flatten()
            .any(|p| p == provider)
    }
}

pub const METRICS: [(&str, &str); 3] = [("cost", "Cost"), ("tokens", "Tokens"), ("limits", "Limits")];
pub const WINDOWS: [(u32, &str); 4] = [(1, "Past 24h"), (7, "7 days"), (30, "30 days"), (90, "90 days")];

/// `PROVIDER_PRESENTATION` in `PROVIDER_ORDER`: kind, label, driver.
pub const PROVIDERS: [(&str, &str, &str); 8] = [
    ("codex", "Codex", "codex"),
    ("claude", "Claude Code", "claudeAgent"),
    ("grok", "Grok Build", "grok"),
    ("cursor", "Cursor", "cursor"),
    ("opencode", "OpenCode", "opencode"),
    ("antigravity", "Antigravity", "antigravity"),
    ("pi", "Pi", "pi"),
    ("muse", "Muse Code", "muse"),
];

pub fn provider_label(kind: &str) -> &str {
    PROVIDERS
        .iter()
        .find(|p| p.0 == kind)
        .map_or(kind, |p| p.1)
}

pub fn provider_driver(kind: &str) -> &str {
    PROVIDERS
        .iter()
        .find(|p| p.0 == kind)
        .map_or(kind, |p| p.2)
}

pub fn driver_provider(driver: &str) -> Option<&'static str> {
    PROVIDERS.iter().find(|p| p.2 == driver).map(|p| p.0)
}

/// `PROVIDER_PRESENTATION[...].color` as sRGB; `None` is `--contrast-foreground`, and Grok mixes
/// it 72% into the page.
pub fn provider_color(kind: &str) -> Option<u32> {
    Some(match kind {
        "claude" => 0xd97757,
        "cursor" => 0x8b8b8b,
        "opencode" => 0x5b9bbd,
        "antigravity" => 0x8c7bd1,
        "pi" => 0x4d9f8a,
        "muse" => 0x0866ff,
        _ => return None,
    })
}

/// The viewer's IANA zone (`Intl.DateTimeFormat().resolvedOptions().timeZone`).
pub fn local_time_zone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':');
        if tz.contains('/') || tz == "UTC" {
            return tz.to_owned();
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let path = target.to_string_lossy().into_owned();
        if let Some((_, zone)) = path.split_once("zoneinfo/") {
            return zone.to_owned();
        }
    }
    if let Ok(zone) = std::fs::read_to_string("/etc/timezone") {
        let zone = zone.trim();
        if !zone.is_empty() {
            return zone.to_owned();
        }
    }
    "UTC".into()
}

/// `makeWindow`: the last `days` calendar days in the viewer's zone, or the past 24 hours by hour.
pub fn make_window(days: u32, now: chrono::DateTime<chrono::Local>) -> Value {
    let zone = local_time_zone();
    let until_day = now.format("%Y-%m-%d").to_string();
    if days == 1 {
        let until_ms = now.timestamp_millis().div_euclid(MINUTE) * MINUTE;
        let until = chrono::DateTime::from_timestamp_millis(until_ms).unwrap_or_default();
        let since = until - chrono::Duration::hours(24);
        let local = |at: chrono::DateTime<chrono::Utc>| {
            at.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()
        };
        return json!({
            "sinceDay": local(since),
            "untilDay": local(until),
            "timeZone": zone,
            "resolution": "hour",
            "sinceTime": since.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "untilTime": until.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        });
    }
    let since = now.date_naive() - chrono::Duration::days(i64::from(days) - 1);
    json!({
        "sinceDay": since.format("%Y-%m-%d").to_string(),
        "untilDay": until_day,
        "timeZone": zone,
        "resolution": "day",
    })
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    #[serde(default)]
    pub uncached_input_tokens: f64,
    #[serde(default)]
    pub cached_input_tokens: f64,
    #[serde(default)]
    pub cache_creation_tokens: f64,
    #[serde(default)]
    pub output_tokens: f64,
    #[serde(default)]
    pub reasoning_tokens: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryCost {
    #[serde(default)]
    pub input: f64,
    #[serde(default)]
    pub cache_read: f64,
    #[serde(default)]
    pub cache_write: f64,
    #[serde(default)]
    pub output: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    pub day: String,
    #[serde(default)]
    pub hour_start: Option<String>,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub source_path: Option<String>,
    pub totals: Totals,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub cache_savings_usd: f64,
    #[serde(default)]
    pub category_cost_usd: Option<CategoryCost>,
    #[serde(default)]
    pub fast_cost_usd: Option<f64>,
    #[serde(default)]
    pub ultrafast_cost_usd: Option<f64>,
    #[serde(default)]
    pub speed_premium_usd: Option<f64>,
    #[serde(default)]
    pub cost_source: String,
    #[serde(default)]
    pub records: f64,
    #[serde(default)]
    pub unpriced_records: f64,
    #[serde(default)]
    pub unpriced_tokens: Option<f64>,
}

impl Bucket {
    /// Reasoning is already part of output.
    fn tokens(&self) -> f64 {
        self.totals.uncached_input_tokens
            + self.totals.cached_input_tokens
            + self.totals.cache_creation_tokens
            + self.totals.output_tokens
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprint {
    pub provider: String,
    #[serde(default)]
    pub resolved_home_path: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub fingerprint: Fingerprint,
    pub status: String,
    #[serde(default)]
    pub distinct_sessions: f64,
    #[serde(default)]
    pub malformed_records: u64,
    #[serde(default)]
    pub message: Option<String>,
}

/// `UsageAccessRequest`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRequest {
    pub instance_id: String,
    pub driver: String,
    pub provider: String,
}

/// `UsageSummary`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub contract_version: u64,
    pub buckets: Vec<Bucket>,
    pub sources: Vec<Source>,
    pub access_requests: Vec<AccessRequest>,
}

impl Summary {
    pub fn parse(value: &Value) -> Self {
        Self {
            contract_version: value
                .get("contractVersion")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            buckets: super::decode_list(value.get("buckets")),
            sources: super::decode_list(value.get("sources")),
            access_requests: super::decode_list(value.get("accessRequests")),
        }
    }

    pub fn compatible(&self) -> bool {
        (MERGE_COMPATIBLE_SINCE..=CONTRACT_VERSION).contains(&self.contract_version)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderTotals {
    pub provider: String,
    pub cost_usd: f64,
    pub total_tokens: f64,
    pub sessions: f64,
    pub cost_share: f64,
    pub token_share: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelTotals {
    pub model: String,
    pub provider: String,
    pub cost_usd: f64,
    pub total_tokens: f64,
    pub records: f64,
    pub unpriced_records: f64,
    pub cost_share: f64,
    pub token_share: f64,
}

impl ModelTotals {
    /// `isModelCostUnknown`.
    pub fn cost_unknown(&self) -> bool {
        self.records > 0. && self.unpriced_records >= self.records
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Period {
    /// The day, or the hour's start for hourly windows.
    pub key: String,
    pub cost_usd: f64,
    pub total_tokens: f64,
    pub by_provider: BTreeMap<String, (f64, f64)>,
}

/// `MergedUsage`, for one environment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Merged {
    pub cost_usd: f64,
    pub uncached_input_tokens: f64,
    pub cached_input_tokens: f64,
    pub cache_creation_tokens: f64,
    pub output_tokens: f64,
    pub total_tokens: f64,
    pub sessions: f64,
    pub providers: Vec<ProviderTotals>,
    pub models: Vec<ModelTotals>,
    pub daily: Vec<Period>,
    pub hourly: Vec<Period>,
    pub unpriced_share: f64,
    pub cache_savings_usd: f64,
    pub category: (f64, f64, f64, f64, f64),
    pub speed: (f64, f64, f64, f64),
    pub contract_mismatch: bool,
}

/// `mergeUsage` for a single environment: its sources own their buckets (a missing source owns
/// none), and sessions count each directory's distinct sessions once.
pub fn merge(summary: Option<&Summary>, hidden: &dyn Fn(&str) -> bool) -> Merged {
    let Some(summary) = summary else {
        return Merged::default();
    };
    if !summary.compatible() {
        return Merged {
            contract_mismatch: true,
            ..Merged::default()
        };
    }
    let owned: Vec<&Source> = summary
        .sources
        .iter()
        .filter(|s| s.status != "missing" && !hidden(&s.fingerprint.provider))
        .collect();
    let owned_providers: HashSet<&str> = owned.iter().map(|s| s.fingerprint.provider.as_str()).collect();
    let owned_sources: HashSet<(&str, &str)> = owned
        .iter()
        .map(|s| (s.fingerprint.provider.as_str(), s.fingerprint.resolved_home_path.as_str()))
        .collect();
    let mut merged = Merged::default();
    let mut provider_acc: BTreeMap<String, ProviderTotals> = BTreeMap::new();
    for source in &owned {
        merged.sessions += source.distinct_sessions;
        if source.distinct_sessions > 0. {
            let entry = provider_acc
                .entry(source.fingerprint.provider.clone())
                .or_insert_with(|| ProviderTotals {
                    provider: source.fingerprint.provider.clone(),
                    ..Default::default()
                });
            entry.sessions += source.distinct_sessions;
        }
    }
    let mut models: BTreeMap<(String, String), ModelTotals> = BTreeMap::new();
    let mut daily: BTreeMap<String, Period> = BTreeMap::new();
    let mut hourly: BTreeMap<String, Period> = BTreeMap::new();
    let (mut records, mut unpriced, mut cat) = (0., 0., CategoryCost::default());
    let (mut fast, mut ultrafast, mut premium) = (0., 0., 0.);
    for bucket in &summary.buckets {
        if hidden(&bucket.provider) {
            continue;
        }
        let mine = match &bucket.source_path {
            None => owned_providers.contains(bucket.provider.as_str()),
            Some(path) => owned_sources.contains(&(bucket.provider.as_str(), path.as_str())),
        };
        if !mine {
            continue;
        }
        let tokens = bucket.tokens();
        merged.cost_usd += bucket.cost_usd;
        merged.cache_savings_usd += bucket.cache_savings_usd;
        merged.uncached_input_tokens += bucket.totals.uncached_input_tokens;
        merged.cached_input_tokens += bucket.totals.cached_input_tokens;
        merged.cache_creation_tokens += bucket.totals.cache_creation_tokens;
        merged.output_tokens += bucket.totals.output_tokens;
        records += bucket.records;
        unpriced += bucket.unpriced_records;
        if let Some(c) = &bucket.category_cost_usd {
            cat.input += c.input;
            cat.cache_read += c.cache_read;
            cat.cache_write += c.cache_write;
            cat.output += c.output;
        }
        fast += bucket.fast_cost_usd.unwrap_or(0.);
        ultrafast += bucket.ultrafast_cost_usd.unwrap_or(0.);
        premium += bucket.speed_premium_usd.unwrap_or(0.);
        let provider = provider_acc
            .entry(bucket.provider.clone())
            .or_insert_with(|| ProviderTotals {
                provider: bucket.provider.clone(),
                ..Default::default()
            });
        provider.cost_usd += bucket.cost_usd;
        provider.total_tokens += tokens;
        let model = models
            .entry((bucket.provider.clone(), bucket.model.clone()))
            .or_insert_with(|| ModelTotals {
                model: bucket.model.clone(),
                provider: bucket.provider.clone(),
                ..Default::default()
            });
        model.cost_usd += bucket.cost_usd;
        model.total_tokens += tokens;
        model.records += bucket.records;
        model.unpriced_records += bucket.unpriced_records;
        let add = |map: &mut BTreeMap<String, Period>, key: &str| {
            let period = map.entry(key.to_owned()).or_insert_with(|| Period {
                key: key.to_owned(),
                ..Default::default()
            });
            period.cost_usd += bucket.cost_usd;
            period.total_tokens += tokens;
            let cell = period.by_provider.entry(bucket.provider.clone()).or_default();
            cell.0 += bucket.cost_usd;
            cell.1 += tokens;
        };
        add(&mut daily, &bucket.day);
        if let Some(hour) = &bucket.hour_start {
            add(&mut hourly, hour);
        }
    }
    merged.total_tokens = merged.uncached_input_tokens
        + merged.cached_input_tokens
        + merged.cache_creation_tokens
        + merged.output_tokens;
    let (cost, tokens) = (merged.cost_usd, merged.total_tokens);
    let share = |part: f64, whole: f64| if whole == 0. { 0. } else { part / whole };
    merged.providers = provider_acc
        .into_values()
        .map(|mut p| {
            p.cost_share = share(p.cost_usd, cost);
            p.token_share = share(p.total_tokens, tokens);
            p
        })
        .collect();
    merged
        .providers
        .sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));
    merged.models = models
        .into_values()
        .map(|mut m| {
            m.cost_share = share(m.cost_usd, cost);
            m.token_share = share(m.total_tokens, tokens);
            m
        })
        .collect();
    merged.models.sort_by(|a, b| {
        b.cost_usd
            .total_cmp(&a.cost_usd)
            .then(b.total_tokens.total_cmp(&a.total_tokens))
    });
    merged.daily = daily.into_values().collect();
    merged.hourly = hourly.into_values().collect();
    merged.unpriced_share = share(unpriced, records);
    merged.category = (
        cat.input,
        cat.cache_read,
        cat.cache_write,
        cat.output,
        (cost - cat.input - cat.cache_read - cat.cache_write - cat.output).max(0.),
    );
    merged.speed = ((cost - fast - ultrafast).max(0.), fast, ultrafast, premium);
    merged
}

/// `providersWithUsage` in `PROVIDER_ORDER`, ranked by the metric (`rankProvidersByMetric`).
pub fn ranked_providers(merged: &Merged, metric: &str) -> Vec<String> {
    let value = |kind: &str| {
        merged
            .providers
            .iter()
            .find(|p| p.provider == kind)
            .map_or(0., |p| if metric == "cost" { p.cost_usd } else { p.total_tokens })
    };
    let mut active: Vec<String> = PROVIDERS
        .iter()
        .map(|p| p.0)
        .filter(|kind| {
            merged
                .providers
                .iter()
                .any(|p| p.provider == *kind && (p.total_tokens > 0. || p.cost_usd > 0.))
        })
        .map(str::to_owned)
        .collect();
    active.sort_by(|a, b| value(b).total_cmp(&value(a)));
    active
}

/// `usageSourceMessages`: what a partial or failed read says about itself.
pub fn source_messages(summary: &Summary, hidden: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut messages: Vec<String> = Vec::new();
    let mut malformed = 0;
    for source in summary.sources.iter().filter(|s| !hidden(&s.fingerprint.provider)) {
        if source.status != "partial"
            && source.status != "failed"
            && source.fingerprint.provider != "cursor"
            && !(source.status == "missing" && source.malformed_records > 0)
        {
            continue;
        }
        let mut message = source.message.clone();
        if source.malformed_records > 0 {
            malformed += source.malformed_records;
            let warning = malformed_warning(source.malformed_records);
            if let Some(m) = message.as_mut()
                && m.ends_with(&warning)
            {
                *m = m[..m.len() - warning.len()].trim().to_owned();
            }
        }
        if let Some(m) = message.filter(|m| !m.is_empty())
            && !messages.contains(&m)
        {
            messages.push(m);
        }
    }
    if malformed > 0 {
        messages.push(t_with(
            "{count, plural, one {{count} malformed or inconsistent usage record was skipped; usage may be incomplete.} other {{count} malformed or inconsistent usage records were skipped; usage may be incomplete.}}",
            &[("count", &crate::i18n::number(malformed))],
        ));
    }
    messages
}

fn malformed_warning(count: u64) -> String {
    format!(
        "{count} malformed or inconsistent usage record(s) were skipped; usage may be incomplete."
    )
}

/// `unansweredUsageAccessRequests`: the agents the summary asked about that the live settings
/// still have no answer for, and that are still enabled.
pub fn unanswered_access(
    summary: Option<&Summary>,
    settings: &Value,
    providers: &[Provider],
) -> Vec<AccessRequest> {
    let Some(summary) = summary else {
        return Vec::new();
    };
    summary
        .access_requests
        .iter()
        .filter(|request| {
            settings
                .pointer(&format!("/providerInstances/{}/usageAccess", request.instance_id))
                .is_none_or(Value::is_null)
                && providers
                    .iter()
                    .any(|p| p.instance_id == request.instance_id && p.enabled)
        })
        .cloned()
        .collect()
}

/// `usageAccessReadsLabel`.
pub fn access_reads_label(driver: &str) -> String {
    match driver {
        "claudeAgent" | "grok" => t("Session history and sign-in"),
        "opencode" => t("Usage database and Go key"),
        "antigravity" => t("Conversation history"),
        "cursor" => t("Account usage from Cursor"),
        _ => t("Session history"),
    }
}

/// `withProviderUsageAccess`: the instance as saved, with the answer.
pub fn with_usage_access(settings: &Value, instance_id: &str, driver: &str, access: &str) -> Value {
    let mut instance = settings
        .pointer(&format!("/providerInstances/{instance_id}"))
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({"driver": driver}));
    instance["usageAccess"] = json!(access);
    instance
}

fn group_thousands(digits: &str) -> String {
    let mut out = String::new();
    for (index, c) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `formatUsd` (en-US, two decimals).
pub fn format_usd(value: f64) -> String {
    let cents = (value.abs() * 100.).round() as u64;
    let sign = if value < 0. && cents > 0 { "-" } else { "" };
    format!(
        "{sign}${}.{:02}",
        group_thousands(&(cents / 100).to_string()),
        cents % 100
    )
}

/// `formatUsd(value, locale)`: `Intl.NumberFormat(locale, { style: "currency", currency: "USD" })`
/// in the active language.
pub fn format_usd_local(value: f64) -> String {
    let locale = crate::i18n::locale();
    if locale == "en" {
        return format_usd(value);
    }
    let cents = (value.abs() * 100.).round() as u64;
    let amount = crate::i18n::number(format!("{}.{:02}", cents / 100, cents % 100));
    let sign = match (value < 0. && cents > 0, locale) {
        (false, _) => "",
        (true, "sv") => "\u{2212}",
        (true, _) => "-",
    };
    match locale {
        "ja" => format!("{sign}${amount}"),
        "ko" | "zh" => format!("{sign}US${amount}"),
        "pt-BR" => format!("{sign}US$\u{a0}{amount}"),
        "es" | "sv" => format!("{sign}{amount}\u{a0}US$"),
        "fr" => format!("{sign}{amount}\u{a0}$US"),
        "pl" => format!("{sign}{amount}\u{a0}USD"),
        _ => format!("{sign}{amount}\u{a0}$"),
    }
}

/// `formatCount(value, locale)` in the active language.
pub fn format_count_local(value: f64) -> String {
    crate::i18n::number(value.round() as i64)
}

/// `formatCount`.
pub fn format_count(value: f64) -> String {
    let rounded = value.round();
    let sign = if rounded < 0. { "-" } else { "" };
    format!("{sign}{}", group_thousands(&(rounded.abs() as u64).to_string()))
}

fn trim(value: f64) -> String {
    let abs = value.abs();
    let digits = if abs >= 100. {
        0
    } else if abs >= 10. {
        1
    } else {
        2
    };
    let text = format!("{value:.digits$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// `formatTokens`: 1.25K, 3.4M, …
pub fn format_tokens(value: f64) -> String {
    if value.round().abs() < 1e3 {
        return format_count(value);
    }
    let suffixes = ["K", "M", "B", "T"];
    let mut scaled = value / 1e3;
    let mut unit = 0;
    while trim(scaled).parse::<f64>().unwrap_or(0.).abs() >= 1e3 && unit < suffixes.len() - 1 {
        scaled /= 1e3;
        unit += 1;
    }
    format!("{}{}", trim(scaled), suffixes[unit])
}

/// `formatPercent` with one decimal.
pub fn format_percent(share: f64) -> String {
    let percent = share * 100.;
    if percent > 0. && percent < 0.1 {
        return "<0.1%".into();
    }
    if percent < 100. && percent > 99.9 {
        return ">99.9%".into();
    }
    format!("{percent:.1}%")
}

/// `formatDayShort(day, locale)`: `Jan 5`, or `Intl.DateTimeFormat(locale, { month: "short",
/// day: "numeric" })` in another language.
pub fn format_day_short(day: &str) -> String {
    let parts: Vec<u32> = day.split('-').filter_map(|p| p.parse().ok()).collect();
    let [_, month, day_of_month] = parts.as_slice() else {
        return day.to_owned();
    };
    if !(1..=12).contains(month) {
        return day.to_owned();
    }
    let index = *month as usize - 1;
    let name = |names: [&'static str; 12]| names[index];
    let d = day_of_month;
    match crate::i18n::locale() {
        "de" => format!(
            "{d}. {}",
            name(["Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez."])
        ),
        "es" => format!(
            "{d} {}",
            name(["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"])
        ),
        "fr" => format!(
            "{d} {}",
            name(["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."])
        ),
        "pl" => format!(
            "{d} {}",
            name(["sty", "lut", "mar", "kwi", "maj", "cze", "lip", "sie", "wrz", "paź", "lis", "gru"])
        ),
        "pt-BR" => format!(
            "{d} de {}",
            name(["jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.", "dez."])
        ),
        "ru" => format!(
            "{d} {}",
            name(["янв.", "февр.", "мар.", "апр.", "мая", "июн.", "июл.", "авг.", "сент.", "окт.", "нояб.", "дек."])
        ),
        "sv" => format!(
            "{d} {}",
            name(["jan.", "feb.", "mars", "apr.", "maj", "juni", "juli", "aug.", "sep.", "okt.", "nov.", "dec."])
        ),
        "ja" | "zh" => format!("{month}月{d}日"),
        "ko" => format!("{month}월 {d}일"),
        _ => format!(
            "{} {d}",
            name(["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"])
        ),
    }
}

/// `formatHourShort(hourStart, zone, hour12, locale)` in the viewer's zone: `3 PM` or `15:00`,
/// as `Intl.DateTimeFormat` writes the hour in the active language.
pub fn format_hour_short(hour_start: &str, hour12: bool) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(hour_start) else {
        return hour_start.to_owned();
    };
    let local = at.with_timezone(&chrono::Local);
    let locale = crate::i18n::locale();
    if !hour12 {
        let hour = local.format("%H:00");
        return match locale {
            "de" => format!("{hour} Uhr"),
            "fr" => format!("{hour} h"),
            "ja" => format!("{hour}時"),
            "zh" => format!("{hour}时"),
            "ko" => format!("{hour}시"),
            _ => hour.to_string(),
        };
    }
    let hour = local.format("%-I");
    let pm = local.format("%p").to_string() == "PM";
    let pick = |am: &'static str, after: &'static str| if pm { after } else { am };
    match locale {
        "es" => format!("{hour} {}", pick("a. m.", "p. m.")),
        "sv" => format!("{hour} {}", pick("fm", "em")),
        "ja" => format!("{}{hour}時", pick("午前", "午後")),
        "ko" => format!("{} {hour}시", pick("오전", "오후")),
        "zh" => format!("{}{hour}时", pick("上午", "下午")),
        _ => format!("{hour} {}", pick("AM", "PM")),
    }
}

/// `enumerateDays`.
pub fn enumerate_days(since: &str, until: &str) -> Vec<String> {
    let parse = |d: &str| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok();
    let (Some(mut day), Some(end)) = (parse(since), parse(until)) else {
        return Vec::new();
    };
    let mut days = Vec::new();
    while day <= end && days.len() < 400 {
        days.push(day.format("%Y-%m-%d").to_string());
        day += chrono::Duration::days(1);
    }
    days
}

/// `enumerateHourStarts`.
pub fn enumerate_hours(since: &str, until: &str) -> Vec<String> {
    let (Ok(start), Ok(end)) = (
        chrono::DateTime::parse_from_rfc3339(since),
        chrono::DateTime::parse_from_rfc3339(until),
    ) else {
        return Vec::new();
    };
    let mut cursor = start.with_timezone(&chrono::Utc);
    let end = end.with_timezone(&chrono::Utc);
    let mut hours = Vec::new();
    while cursor < end && hours.len() < 48 {
        hours.push(cursor.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        cursor += chrono::Duration::hours(1);
    }
    hours
}

/// `ServerProviderUsageWindow`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWindow {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub used_percent: f64,
    #[serde(default)]
    pub resets_at: Option<String>,
    #[serde(default)]
    pub window_duration_mins: Option<i64>,
}

impl LimitWindow {
    /// `remainingPercent`.
    pub fn remaining(&self) -> i64 {
        (100. - self.used_percent.clamp(0., 100.)).round() as i64
    }

    fn resets_ms(&self) -> Option<i64> {
        super::timestamp_ms(self.resets_at.as_deref())
    }

    fn elapsed(&self, now: i64) -> Option<f64> {
        let resets = self.resets_ms()?;
        let length = self.window_duration_mins? * MINUTE;
        (length > 0).then(|| ((length - (resets - now)) as f64 / length as f64).clamp(0., 1.))
    }

    /// `paceRemainingPercent`.
    pub fn pace_remaining(&self, now: i64) -> Option<i64> {
        self.elapsed(now).map(|e| ((1. - e) * 100.).round() as i64)
    }

    /// `paceOf`: ahead, on or under even spending.
    pub fn pace(&self, now: i64) -> Option<&'static str> {
        let gap = self.used_percent - self.elapsed(now)? * 100.;
        Some(if gap > 5. {
            "ahead"
        } else if gap < -5. {
            "under"
        } else {
            "on"
        })
    }

    /// `formatResetsIn`.
    pub fn resets_in(&self, now: i64) -> Option<String> {
        let at = self.resets_ms()?;
        Some(if at <= now {
            t("resets now")
        } else if at - now < MINUTE {
            t("Resets momentarily")
        } else {
            t_with("resets in {duration}", &[("duration", &format_duration(at - now))])
        })
    }
}

/// `formatDuration`.
pub fn format_duration(ms: i64) -> String {
    let ms = ms.max(0);
    let (days, hours, minutes) = (ms / DAY, (ms % DAY) / HOUR, (ms % HOUR) / MINUTE);
    let n = crate::i18n::number;
    if days > 0 {
        t_with("{days}d {hours}h", &[("days", &n(days)), ("hours", &n(hours))])
    } else if hours > 0 {
        t_with("{hours}h {minutes}m", &[("hours", &n(hours)), ("minutes", &n(minutes))])
    } else {
        t_with("{minutes}m", &[("minutes", &n(minutes))])
    }
}

fn window_kind_rank(kind: &str) -> u8 {
    match kind {
        "session" => 0,
        "weekly" => 1,
        "monthly" => 2,
        _ => 3,
    }
}

/// One agent's limits as the Limits tab lists them (`collectLimitPools` for one account each).
#[derive(Clone, Debug, PartialEq)]
pub struct LimitPool {
    pub driver: String,
    pub label: String,
    pub accent: Option<String>,
    pub windows: Vec<LimitWindow>,
}

/// `providersWithLimits` → pools, and `collectLimitNotices`.
pub fn limit_pools(providers: &[Provider], hidden: &dyn Fn(&str) -> bool) -> (Vec<LimitPool>, Vec<String>) {
    let mut pools: Vec<LimitPool> = Vec::new();
    let mut notices: Vec<String> = Vec::new();
    for provider in providers {
        let limits = provider.raw.get("usageLimits");
        if !provider.enabled || !provider.installed || !provider.available() || limits.is_none() {
            continue;
        }
        if driver_provider(&provider.driver).is_some_and(hidden) {
            continue;
        }
        let limits = limits.unwrap_or(&Value::Null);
        let name = if provider.display_name.trim().is_empty() {
            provider.driver.clone()
        } else {
            provider.display_name.clone()
        };
        let unavailable = limits.get("unavailable");
        let reason = unavailable.and_then(|u| u.get("reason")).and_then(Value::as_str);
        let message = unavailable
            .and_then(|u| u.get("message"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut windows: Vec<LimitWindow> = super::decode_list(limits.get("windows"));
        let bare_unsupported =
            reason == Some("unsupported") && (message.is_none() || limits.get("externalUsage").is_some());
        if !bare_unsupported {
            let notice = if limits.get("needsUsageAccess").and_then(Value::as_bool) == Some(true) {
                Some(t("Allow usage access to show this agent's limits."))
            } else if reason == Some("unsupported") {
                Some(message.clone().unwrap_or_else(|| t("This account has no subscription limits.")))
            } else if reason == Some("probeFailed") {
                Some(message.clone().unwrap_or_else(|| t("Could not read limits.")))
            } else if windows.is_empty() {
                Some(t("No limits reported."))
            } else {
                None
            };
            if let Some(notice) = notice {
                let line = format!("{name}: {notice}");
                if !notices.contains(&line) {
                    notices.push(line);
                }
            }
        }
        if windows.is_empty() {
            continue;
        }
        windows.sort_by_key(|w| window_kind_rank(&w.kind));
        let label = super::config::driver_label(&provider.driver).to_owned();
        match pools.iter_mut().find(|p| p.driver == provider.driver) {
            Some(pool) => {
                for window in windows {
                    if !pool.windows.iter().any(|w| w.id == window.id) {
                        pool.windows.push(window);
                    }
                }
            }
            None => pools.push(LimitPool {
                driver: provider.driver.clone(),
                label,
                accent: provider
                    .raw
                    .get("accentColor")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                windows,
            }),
        }
    }
    (pools, notices)
}

/// The figures a provider row shows: `{share} of cost · {tokens} tokens`.
pub fn provider_line(totals: Option<&ProviderTotals>, metric: &str) -> String {
    let (cost, tokens, share) = totals.map_or((0., 0., 0.), |t| {
        (
            t.cost_usd,
            t.total_tokens,
            if metric == "cost" { t.cost_share } else { t.token_share },
        )
    });
    if metric == "cost" {
        t_with(
            "{share} of cost · {tokens} {n, plural, one {token} other {tokens}}",
            &[
                ("share", &format_percent(share)),
                ("tokens", &format_tokens(tokens)),
                ("n", &tokens.round().to_string()),
            ],
        )
    } else {
        t_with(
            "{share} of tokens · {cost}",
            &[("share", &format_percent(share)), ("cost", &format_usd_local(cost))],
        )
    }
}

pub fn sessions_label(count: f64) -> String {
    t_with(
        "{count, plural, one {{formatted} session} other {{formatted} sessions}}",
        &[("count", &count.to_string()), ("formatted", &format_count_local(count))],
    )
}

/// `modelShare`: an unpriced model has no share of cost.
pub fn model_share(model: &ModelTotals, metric: &str) -> Option<f64> {
    if metric == "tokens" {
        Some(model.token_share)
    } else if model.cost_unknown() {
        None
    } else {
        Some(model.cost_share)
    }
}

/// The usage summary keyed by its window, so a reply for an older window is dropped.
pub fn window_key(window: &Value) -> String {
    let field = |k: &str| window.get(k).map(Value::to_string).unwrap_or_default();
    ["sinceDay", "untilDay", "timeZone", "resolution", "sinceTime", "untilTime"]
        .iter()
        .map(|k| field(k))
        .collect::<Vec<_>>()
        .join("|")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_format_like_the_web() {
        assert_eq!(format_usd(1234.5), "$1,234.50");
        assert_eq!(format_usd(0.), "$0.00");
        assert_eq!(format_tokens(999.), "999");
        assert_eq!(format_tokens(1250.), "1.25K");
        assert_eq!(format_tokens(999_999.), "1M");
        assert_eq!(format_tokens(12_345_678.), "12.3M");
        assert_eq!(format_percent(0.0004), "<0.1%");
        assert_eq!(format_percent(0.5), "50.0%");
        assert_eq!(format_percent(0.9999), ">99.9%");
        assert_eq!(format_count(1234567.), "1,234,567");
        assert_eq!(format_day_short("2026-03-07"), "Mar 7");
        assert_eq!(format_duration(26 * HOUR + 5 * MINUTE), "1d 2h");
    }

    #[test]
    fn merge_keeps_owned_sources_and_sums_by_provider() {
        let summary = Summary::parse(&json!({
            "contractVersion": 6,
            "buckets": [
                {"day": "2026-01-01", "provider": "claude", "model": "opus", "sourcePath": "/h",
                 "totals": {"uncachedInputTokens": 100, "cachedInputTokens": 0,
                            "cacheCreationTokens": 0, "outputTokens": 50, "reasoningTokens": 10},
                 "costUsd": 2.0, "cacheSavingsUsd": 0, "costSource": "modelPriced",
                 "records": 2, "unpricedRecords": 0, "sessions": 1},
                {"day": "2026-01-02", "provider": "codex", "model": "gpt", "sourcePath": "/gone",
                 "totals": {"uncachedInputTokens": 5, "cachedInputTokens": 0,
                            "cacheCreationTokens": 0, "outputTokens": 5, "reasoningTokens": 0},
                 "costUsd": 1.0, "cacheSavingsUsd": 0, "costSource": "modelPriced",
                 "records": 1, "unpricedRecords": 0, "sessions": 1},
            ],
            "sources": [
                {"fingerprint": {"hostId": "h", "provider": "claude", "resolvedHomePath": "/h", "volumeId": ""},
                 "status": "ok", "scannedFiles": 1, "skippedFiles": 0, "malformedRecords": 0,
                 "distinctSessions": 3, "message": null},
                {"fingerprint": {"hostId": "h", "provider": "codex", "resolvedHomePath": "/gone", "volumeId": ""},
                 "status": "missing", "scannedFiles": 0, "skippedFiles": 0, "malformedRecords": 0,
                 "distinctSessions": 0, "message": null},
            ],
            "accessRequests": [{"instanceId": "codex", "driver": "codex", "provider": "codex", "paths": []}],
        }));
        let merged = merge(Some(&summary), &|_| false);
        assert_eq!(merged.cost_usd, 2.0);
        assert_eq!(merged.total_tokens, 150.);
        assert_eq!(merged.sessions, 3.);
        assert_eq!(merged.providers.len(), 1);
        assert_eq!(merged.daily.len(), 1);
        assert_eq!(ranked_providers(&merged, "cost"), ["claude"]);
        let hidden = merge(Some(&summary), &|p| p == "claude");
        assert_eq!(hidden.cost_usd, 0.);
    }

    #[test]
    fn limit_windows_report_pace_and_reset() {
        let window: LimitWindow = serde_json::from_value(json!({
            "id": "w", "kind": "weekly", "label": "Weekly", "usedPercent": 80,
            "resetsAt": "2026-01-08T00:00:00Z", "windowDurationMins": 10080,
        }))
        .unwrap();
        let now = super::super::timestamp_ms(Some("2026-01-04T12:00:00Z")).unwrap();
        assert_eq!(window.remaining(), 20);
        assert_eq!(window.pace(now), Some("ahead"));
        assert_eq!(window.pace_remaining(now), Some(50));
        assert_eq!(window.resets_in(now).as_deref(), Some("resets in 3d 12h"));
    }

    #[test]
    fn day_windows_span_whole_days() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-03-07T10:00:00+00:00")
            .unwrap()
            .with_timezone(&chrono::Local);
        let window = make_window(7, now);
        assert_eq!(window["resolution"], "day");
        let days = enumerate_days(
            window["sinceDay"].as_str().unwrap(),
            window["untilDay"].as_str().unwrap(),
        );
        assert_eq!(days.len(), 7);
        let hours = make_window(1, now);
        assert_eq!(
            enumerate_hours(
                hours["sinceTime"].as_str().unwrap(),
                hours["untilTime"].as_str().unwrap()
            )
            .len(),
            24
        );
    }
}
