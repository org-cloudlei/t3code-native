//! Host pressure notices: `packages/contracts/src/resourceTelemetry.ts` and
//! `packages/client-runtime/src/hostPressureDismissals.ts`.

use serde::{Deserialize, Serialize};
use crate::i18n::{t, t_with};
use serde_json::Value;

pub const KINDS: [&str; 4] = ["memory", "disk", "cpu", "io"];
const HOUR_MS: i64 = 60 * 60 * 1000;

/// One machine's warning of one kind, hidden on this device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dismissal {
    pub environment_id: String,
    pub kind: String,
    /// The episode's `severeSince`; null from a server that does not send it.
    pub since: Option<i64>,
    /// When it may show again; null hides it until the episode ends.
    pub until: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hide {
    UntilClear,
    Hour,
    Tomorrow,
}

pub fn severe_kinds(pressure: &Value) -> Vec<&'static str> {
    KINDS
        .into_iter()
        .filter(|kind| pressure.get(*kind).and_then(Value::as_str) == Some("severe"))
        .collect()
}

fn episode(pressure: &Value, kind: &str) -> Option<i64> {
    pressure.pointer(&format!("/severeSince/{kind}")).and_then(Value::as_i64)
}

/// `shownHostPressureKinds`: severe kinds not hidden on this device.
pub fn shown_kinds(
    dismissals: &[Dismissal],
    environment_id: &str,
    pressure: &Value,
    now: i64,
) -> Vec<&'static str> {
    severe_kinds(pressure)
        .into_iter()
        .filter(|kind| {
            !dismissals.iter().any(|d| {
                d.environment_id == environment_id
                    && d.kind == *kind
                    && match d.until {
                        None => d.since == episode(pressure, kind),
                        Some(until) => now < until,
                    }
            })
        })
        .collect()
}

pub fn can_hide_until_clear(pressure: &Value) -> bool {
    pressure.get("severeSince").is_some()
}

/// `hideHostPressure`: hides the shown kinds and drops expired hides.
pub fn hide(
    dismissals: &[Dismissal],
    environment_id: &str,
    pressure: &Value,
    kinds: &[&str],
    hide: Hide,
    now: i64,
    tomorrow_morning: i64,
) -> Vec<Dismissal> {
    let added: Vec<Dismissal> = kinds
        .iter()
        .map(|kind| {
            let since = episode(pressure, kind);
            Dismissal {
                environment_id: environment_id.to_owned(),
                kind: (*kind).to_owned(),
                since,
                until: match hide {
                    Hide::Tomorrow => Some(tomorrow_morning),
                    Hide::Hour => Some(now + HOUR_MS),
                    Hide::UntilClear if since.is_none() => Some(now + HOUR_MS),
                    Hide::UntilClear => None,
                },
            }
        })
        .collect();
    let mut kept: Vec<Dismissal> = dismissals
        .iter()
        .filter(|d| {
            !added
                .iter()
                .any(|a| a.environment_id == d.environment_id && a.kind == d.kind)
                && d.until.is_none_or(|until| now < until)
        })
        .cloned()
        .collect();
    kept.extend(added);
    kept
}

/// `kindTitle`.
pub fn title(kind: &str, name: &str) -> String {
    match kind {
        "memory" => t_with("Memory is slowing agents on {name}", &[("name", name)]),
        "disk" => t_with("{name} is almost out of disk space", &[("name", name)]),
        _ => t_with("{name} is overloaded", &[("name", name)]),
    }
}

/// `kindExplanation`.
pub fn explanation(kind: &str, pressure: &Value) -> String {
    match kind {
        "memory" => t("Agents keep waiting while the system frees up memory, so they may stop responding. Stopping the largest agent helps the rest."),
        "disk" => match pressure.get("diskFreeBytes").and_then(Value::as_u64) {
            Some(free) => t_with(
                "{free} left where T3 Code keeps its data and worktrees. Agents fail once it is full. Remove worktrees you no longer need.",
                &[("free", &format_bytes(free))],
            ),
            None => t("Agents fail once the disk is full. Remove worktrees you no longer need."),
        },
        "cpu" => t("Work waits for a free CPU most of the time, so agents and builds run slowly."),
        _ => t("Work waits on disk reads and writes most of the time, so agents run slowly."),
    }
}

/// Overload covers both CPU and storage stalls, which share one title.
pub fn starts_title_group(kinds: &[&str], index: usize) -> bool {
    fn group(kind: &str) -> &str {
        if kind == "io" { "cpu" } else { kind }
    }
    index == 0 || group(kinds[index]) != group(kinds[index - 1])
}

fn rank(level: Option<&str>) -> u8 {
    match level {
        Some("severe") => 2,
        Some("elevated") => 1,
        _ => 0,
    }
}

/// `hostPressureRanking`: what `heaviestAgents` is ranked by.
pub fn ranked_by_cpu(pressure: &Value) -> bool {
    rank(pressure.get("cpu").and_then(Value::as_str))
        > rank(pressure.get("memory").and_then(Value::as_str))
}

/// `hostPressureAgentUsage`.
pub fn agent_usage(agent: &Value, by_cpu: bool) -> String {
    match agent.get("cpuCores").and_then(Value::as_f64) {
        Some(cores) if by_cpu => t_with(
            "{count, plural, one {{count} core} other {{count} cores}}",
            &[("count", &crate::i18n::number(format_number(cores)))],
        ),

        _ => format_bytes(agent.get("memoryBytes").and_then(Value::as_u64).unwrap_or(0)),
    }
}

/// `hostPressureCulprit`: a thread among the heaviest agents while memory or CPU is severe.
pub fn is_culprit(pressure: Option<&Value>, thread_id: &str) -> bool {
    let Some(pressure) = pressure else {
        return false;
    };
    let severe = |kind: &str| pressure.get(kind).and_then(Value::as_str) == Some("severe");
    (severe("memory") || severe("cpu"))
        && pressure
            .get("heaviestAgents")
            .and_then(Value::as_array)
            .is_some_and(|agents| {
                agents
                    .iter()
                    .any(|a| a.get("threadId").and_then(Value::as_str) == Some(thread_id))
            })
}

fn format_number(value: f64) -> String {
    let rounded = (value * 10.).round() / 10.;
    if rounded.fract() == 0. {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded}")
    }
}

/// `formatScaled`: two decimals under 10, one under 100, else none.
fn format_scaled(value: f64) -> String {
    let two = format!("{value:.2}");
    if two.parse::<f64>().unwrap_or(0.) < 10. {
        return two;
    }
    let one = format!("{value:.1}");
    if one.parse::<f64>().unwrap_or(0.) < 100. {
        return one;
    }
    format!("{value:.0}")
}

/// `formatBytes` (`apps/web/src/lib/formatBytes.ts`): the unit is picked after rounding.
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut next = bytes as f64 / 1024.;
    let mut unit = 0;
    while format_scaled(next).parse::<f64>().unwrap_or(0.) >= 1024. && unit < units.len() - 1 {
        next /= 1024.;
        unit += 1;
    }
    format!("{} {}", format_scaled(next), units[unit])
}

#[cfg(test)]
mod tests {
    use super::{Hide, agent_usage, hide, is_culprit, shown_kinds};
    use serde_json::json;

    #[test]
    fn hides_follow_episodes_and_times() {
        let pressure = json!({"cpu": "severe", "memory": "none", "severeSince": {"cpu": 100}});
        let shown = shown_kinds(&[], "env", &pressure, 1_000);
        assert_eq!(shown, ["cpu"]);
        let hidden = hide(&[], "env", &pressure, &shown, Hide::UntilClear, 1_000, 5_000);
        assert!(shown_kinds(&hidden, "env", &pressure, 2_000).is_empty());
        let next_episode = json!({"cpu": "severe", "severeSince": {"cpu": 900}});
        assert_eq!(shown_kinds(&hidden, "env", &next_episode, 2_000), ["cpu"]);
        let hour = hide(&[], "env", &pressure, &shown, Hide::Hour, 1_000, 5_000);
        assert!(shown_kinds(&hour, "env", &pressure, 1_000 + 3_599_999).is_empty());
        assert_eq!(shown_kinds(&hour, "env", &pressure, 1_000 + 3_600_000), ["cpu"]);
    }

    #[test]
    fn agents_read_like_the_web() {
        assert_eq!(agent_usage(&json!({"cpuCores": 0.5, "memoryBytes": 1}), true), "0.5 cores");
        assert_eq!(agent_usage(&json!({"cpuCores": 1.0, "memoryBytes": 1}), true), "1 core");
        assert_eq!(agent_usage(&json!({"cpuCores": null, "memoryBytes": 1_610_612_736u64}), true), "1.50 GB");
        let pressure = json!({"cpu": "severe", "heaviestAgents": [{"threadId": "t1"}]});
        assert!(is_culprit(Some(&pressure), "t1"));
        assert!(!is_culprit(Some(&pressure), "t2"));
    }
}
