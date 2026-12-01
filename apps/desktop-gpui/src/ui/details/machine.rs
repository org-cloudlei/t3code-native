//! Machine load: `chat/ThreadDetailsMachineLoad.tsx`. CPU, memory and disk on the machine the
//! thread runs on, from `server.getHostResources` (the web's `liveHostResources`, which asks
//! every 5 seconds while the block shows), colored by whether work there stalls.

use crate::i18n::{t, t_ctx, t_with};
use super::usage::{Line, Tone, UsageRow};
use crate::model::host_pressure::format_bytes;
use serde_json::Value;

/// How often the web's `liveHostResources` asks again while the block shows.
pub const REFRESH: std::time::Duration = std::time::Duration::from_secs(5);

/// `HostResourcesSnapshot`.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub sampled_at: u64,
    pub cpu: Option<f64>,
    pub cpu_count: u64,
    pub available_memory: u64,
    pub total_memory: u64,
    pub disk_free: Option<u64>,
    pub disk_total: Option<u64>,
}

impl Sample {
    pub fn parse(value: &Value) -> Option<Self> {
        let u = |key: &str| value.get(key).and_then(Value::as_u64);
        Some(Self {
            sampled_at: u("sampledAt")?,
            cpu: value.get("cpuUtilization").and_then(Value::as_f64),
            cpu_count: u("cpuCount").unwrap_or(0),
            available_memory: u("availableMemoryBytes")?,
            total_memory: u("totalMemoryBytes")?,
            disk_free: u("diskFreeBytes"),
            disk_total: u("diskTotalBytes"),
        })
    }
}

/// The last sample, and the one held when the connection dropped: a reconnecting query keeps its
/// last sample, so the gauges stay hidden until a newer one arrives.
#[derive(Default)]
pub struct State {
    pub sample: Option<Sample>,
    stale: Option<u64>,
}

impl State {
    /// Keeps the sample held when the connection drops, so it is not shown again.
    pub fn connection(&mut self, connected: bool) {
        if !connected && let Some(sample) = &self.sample {
            self.stale = Some(sample.sampled_at);
        }
    }

    pub fn shown(&self, connected: bool) -> Option<&Sample> {
        self.sample
            .as_ref()
            .filter(|s| connected && Some(s.sampled_at) != self.stale)
    }
}

fn tone(level: Option<&str>) -> Option<Tone> {
    match level {
        Some("severe") => Some(Tone::Error),
        Some("elevated") => Some(Tone::Warning),
        _ => None,
    }
}

fn rank(level: Option<&str>) -> u8 {
    match level {
        Some("severe") => 2,
        Some("elevated") => 1,
        _ => 0,
    }
}

fn percent(fraction: f64) -> f64 {
    (fraction.clamp(0., 1.) * 100.).round()
}

/// The rows: CPU, memory, and disk when the server reports it.
pub fn rows(sample: &Sample, pressure: Option<&Value>) -> Vec<UsageRow> {
    let level = |kind: &str| pressure.and_then(|p| p.get(kind)).and_then(Value::as_str);
    // CPU and storage stalls both slow work down, so the CPU row carries the worse of the two.
    let cpu_tone = pressure.and_then(|_| {
        let worst = [level("cpu"), level("io")]
            .into_iter()
            .max_by_key(|l| rank(*l))
            .flatten();
        tone(worst)
    });
    let mut rows = vec![UsageRow {
        label: t_ctx("CPU", "machine load row label"),
        fill: sample.cpu.map(percent),
        tone: cpu_tone,
        tick: None,
        value: sample
            .cpu
            .map_or_else(|| t("Unavailable"), |cpu| format!("{}%", percent(cpu))),
        tooltip: vec![Line::strong(match cpu_tone {
            None => t_with(
                "{count, plural, one {{count} CPU} other {{count} CPUs}}",
                &[("count", &crate::i18n::number(sample.cpu_count))],
            ),
            Some(_) => t("Work waits for a free CPU or for the disk, so agents run slowly."),
        })],
        muted: true,
        opens_usage: false,
        set_up: false,
    }];
    let used = sample.total_memory.saturating_sub(sample.available_memory);
    let memory = level("memory");
    rows.push(UsageRow {
        label: t_ctx("Memory", "machine load row label"),
        fill: (sample.total_memory > 0).then(|| percent(used as f64 / sample.total_memory as f64)),
        tone: tone(memory),
        tick: None,
        value: format!(
            "{} / {}",
            format_bytes(used),
            format_bytes(sample.total_memory)
        ),
        tooltip: vec![Line::strong(match memory {
            None | Some("none") => t_with("{available} available", &[("available", &format_bytes(sample.available_memory))]),
            Some(_) => t("Agents keep waiting while the system frees up memory."),
        })],
        muted: true,
        opens_usage: false,
        set_up: false,
    });
    if let (Some(free), Some(total)) = (sample.disk_free, sample.disk_total)
        && total > 0
    {
        rows.push(UsageRow {
            label: t_ctx("Disk", "machine load row label"),
            fill: Some(percent(total.saturating_sub(free) as f64 / total as f64)),
            tone: tone(level("disk")),
            tick: None,
            value: t_with("{free} free", &[("free", &format_bytes(free))]),
            tooltip: vec![Line::strong(t("Where T3 Code keeps its data and worktrees"))],
            muted: true,
            opens_usage: false,
            set_up: false,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::super::usage::Tone;
    use super::{Sample, State, rows};
    use serde_json::json;

    fn sample() -> Sample {
        Sample::parse(&json!({
            "sampledAt": 10, "cpuUtilization": 0.18, "cpuCount": 16,
            "availableMemoryBytes": 46_448_000_000u64, "totalMemoryBytes": 58_948_000_000u64,
            "diskFreeBytes": 51_540_000_000u64, "diskTotalBytes": 400_000_000_000u64,
        }))
        .unwrap()
    }

    #[test]
    fn the_reference_rows() {
        let rows = rows(&sample(), None);
        let values: Vec<&str> = rows.iter().map(|r| r.value.as_str()).collect();
        assert_eq!(values, ["18%", "11.6 GB / 54.9 GB", "48.0 GB free"]);
        assert_eq!(rows[0].tooltip[0].text, "16 CPUs");
        assert!(rows.iter().all(|r| r.muted && r.tone.is_none()));
    }

    #[test]
    fn pressure_colors_the_rows_and_io_stalls_count_against_the_cpu() {
        let pressure = json!({"cpu": "none", "io": "elevated", "memory": "severe", "disk": "none"});
        let rows = rows(&sample(), Some(&pressure));
        assert_eq!(rows[0].tone, Some(Tone::Warning));
        assert_eq!(rows[1].tone, Some(Tone::Error));
        assert_eq!(
            rows[1].tooltip[0].text,
            "Agents keep waiting while the system frees up memory."
        );
        let older = Sample {
            disk_total: None,
            cpu: None,
            ..sample()
        };
        let rows = super::rows(&older, None);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[0].value.as_str(), rows[0].fill),
            ("Unavailable", None)
        );
    }

    #[test]
    fn a_reconnect_hides_the_gauges_until_a_newer_sample() {
        let mut state = State {
            sample: Some(sample()),
            ..State::default()
        };
        assert!(state.shown(true).is_some());
        state.connection(false);
        assert!(state.shown(false).is_none());
        state.connection(true);
        assert!(state.shown(true).is_none());
        state.sample = Some(Sample {
            sampled_at: 11,
            ..sample()
        });
        assert!(state.shown(true).is_some());
    }
}
