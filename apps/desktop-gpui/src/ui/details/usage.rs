//! Usage limits and Context window: `chat/ThreadDetailsUsage.tsx` and
//! `ThreadDetailsUsage.logic.ts`, with `UsageRow`, which Machine load shares. The context window
//! is `deriveLatestContextWindowSnapshot` (`client-runtime/state/contextWindow.ts`).

use crate::i18n::{t, t_ctx, t_with};
use super::blocks::{SECTION_PADDING, Size, section};
use crate::model::config::ServerConfig;
use crate::model::thread::ThreadDetail;
use crate::model::usage::{LimitWindow, format_duration};
use crate::model::{decode_list, str_field, timestamp_ms};
use crate::state::{Page, Route, Stores};
use crate::ui::widgets::Typography;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::sync::Arc;

const ROW_HEIGHT: f32 = 24.;
/// `gap-x-3` between the grid's columns.
const GAP: f32 = 12.;
/// The label column's `max-w-28`.
const LABEL_MAX: f32 = 112.;
/// The bar column's `minmax(3rem, 1fr)`.
const BAR_MIN: f32 = 48.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Error,
    Warning,
}

/// One tooltip line: the first reads in the foreground, the rest muted.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub strong: bool,
}

impl Line {
    pub fn strong(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            strong: true,
        }
    }

    pub fn muted(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            strong: false,
        }
    }
}

/// `UsageRow`: one label, hairline and value row; the whole row opens its tooltip, and with
/// `opens_usage` the usage page.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRow {
    pub label: String,
    /// The bar's fill from 0 to 100; `None` hides the bar.
    pub fill: Option<f64>,
    pub tone: Option<Tone>,
    /// A marker on the bar, from 0 to 100.
    pub tick: Option<f64>,
    pub value: String,
    pub tooltip: Vec<Line>,
    pub muted: bool,
    pub opens_usage: bool,
    /// "Set up" in place of the value, for usage access.
    pub set_up: bool,
}

impl UsageRow {
    fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            fill: None,
            tone: None,
            tick: None,
            value: value.into(),
            tooltip: Vec::new(),
            muted: false,
            opens_usage: false,
            set_up: false,
        }
    }
}

/// A block of usage rows in their `ThreadDetailsSection`.
pub fn size(rows: usize) -> Size {
    if rows == 0 {
        Size::ZERO
    } else {
        Size::fixed(SECTION_PADDING + ROW_HEIGHT * rows as f32)
    }
}

fn limit_tone(left: i64) -> Option<Tone> {
    if left <= 10 {
        Some(Tone::Error)
    } else if left <= 20 {
        Some(Tone::Warning)
    } else {
        None
    }
}

/// `limitsNotice` (`usageLimitsCopy.ts`).
pub fn limits_notice(limits: &Value) -> Option<String> {
    let message = || {
        limits
            .pointer("/unavailable/message")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    if limits.get("needsUsageAccess").and_then(Value::as_bool) == Some(true) {
        return Some(t("Allow usage access to show this agent's limits."));
    }
    match limits
        .pointer("/unavailable/reason")
        .and_then(Value::as_str)
    {
        Some("unsupported") => {
            Some(message().unwrap_or_else(|| t("This account has no subscription limits.")))
        }
        Some("probeFailed") => Some(message().unwrap_or_else(|| t("Could not read limits."))),
        _ if limits
            .get("windows")
            .and_then(Value::as_array)
            .is_none_or(|w| w.is_empty()) =>
        {
            Some(t("No limits reported."))
        }
        _ => None,
    }
}

/// `formatUpcomingTimestamp` for the viewer's clock: the time today, "tomorrow at", else the
/// date before it.
fn upcoming(iso: &str, now: i64, hour12: bool) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let (Some(at), Some(today)) = (
        timestamp_ms(Some(iso)).and_then(|ms| Local.timestamp_millis_opt(ms).single()),
        Local.timestamp_millis_opt(now).single(),
    ) else {
        return String::new();
    };
    let time = if hour12 {
        at.format("%-I:%M %p").to_string()
    } else {
        at.format("%H:%M").to_string()
    };
    match (at.date_naive() - today.date_naive()).num_days() {
        0 => time,
        1 => t_with("tomorrow at {time}", &[("time", &time)]),
        _ if at.year() == today.year() => format!("{}/{} {time}", at.month(), at.day()),
        _ => format!("{}/{}/{} {time}", at.month(), at.day(), at.year()),
    }
}

/// `LimitRow`.
fn limit_row(window: &LimitWindow, now: i64, account: Option<&str>, hour12: bool) -> UsageRow {
    let left = window.remaining();
    let time_left = window.pace_remaining(now);
    let mut tooltip = vec![Line::strong(t_with(
        "{label}: {left}% left",
        &[("label", &window.label), ("left", &left.to_string())],
    ))];
    if let Some(account) = account {
        tooltip.push(Line::muted(account));
    }
    if let (Some(pace), Some(time_left)) = (window.pace(now), time_left) {
        let pace = match pace {
            "ahead" => t("Ahead of pace"),
            "under" => t("Under pace"),
            _ => t("On pace"),
        };
        let window_left = t_with("{timeLeft}% of the window left", &[("timeLeft", &time_left.to_string())]);
        tooltip.push(Line::muted(format!("{pace} · {window_left}")));
    }
    if let Some(resets) = window.resets_at.as_deref()
        && let Some(at) = timestamp_ms(Some(resets)).filter(|at| *at > now)
    {
        tooltip.push(Line::muted(t_with(
            "Resets in {duration} · {time}",
            &[("duration", &format_duration(at - now)), ("time", &upcoming(resets, now, hour12))],
        )));
    }
    UsageRow {
        fill: Some(left as f64),
        tone: limit_tone(left),
        tick: time_left.map(|t| t as f64),
        tooltip,
        opens_usage: true,
        ..UsageRow::new(window.label.clone(), format!("{left}%"))
    }
}

/// `resolveThreadDetailsLimits` and `resolveThreadHttpQuotas`, then the rows
/// `ThreadDetailsUsage` lists for the thread's provider instance.
pub fn limit_rows(
    instance_id: Option<&str>,
    config: &ServerConfig,
    now: i64,
    hour12: bool,
) -> Vec<UsageRow> {
    let Some(instance_id) = instance_id else {
        return Vec::new();
    };
    let provider = config.provider(instance_id);
    let limits = provider.and_then(|p| p.raw.get("usageLimits").filter(|l| !l.is_null()));
    let quotas: Vec<UsageRow> = config
        .raw
        .get("usageLimitSources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|source| str_field(source, "kind") == Some("http"))
        .flat_map(|source| {
            source
                .get("quotaAccounts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter(|account| str_field(account, "providerInstanceId") == Some(instance_id))
        .flat_map(|account| {
            let label = str_field(account, "label").map(str::to_owned);
            decode_list::<LimitWindow>(account.get("windows"))
                .into_iter()
                .map(move |window| limit_row(&window, now, label.as_deref(), hour12))
        })
        .collect();
    let mut rows = Vec::new();
    if let Some(limits) = limits {
        let notice = limits_notice(limits);
        if limits.get("needsUsageAccess").and_then(Value::as_bool) == Some(true) {
            rows.push(UsageRow {
                set_up: true,
                ..UsageRow::new(
                    t_ctx("Limits", "usage limits row label"),
                    t_ctx("Set up", "allow reading an agent's usage limits"),
                )
            });
        } else if quotas.is_empty() || notice.is_none() {
            match notice {
                Some(notice) => rows.push(UsageRow {
                    tooltip: vec![Line::strong(notice)],
                    opens_usage: true,
                    ..UsageRow::new(t_ctx("Limits", "usage limits row label"), t("Unavailable"))
                }),
                None => rows.extend(
                    decode_list::<LimitWindow>(limits.get("windows"))
                        .iter()
                        .map(|window| limit_row(window, now, None, hour12)),
                ),
            }
        }
    }
    rows.extend(quotas);
    rows
}

/// The fields of `ContextWindowSnapshot` the row reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContextWindow {
    pub used_tokens: f64,
    pub max_tokens: Option<f64>,
    pub used_percentage: Option<f64>,
    pub auto_compact_threshold: Option<f64>,
}

impl ContextWindow {
    fn new(used_tokens: f64, max_tokens: Option<f64>, threshold: Option<f64>) -> Self {
        let used_percentage = max_tokens
            .filter(|max| *max > 0.)
            .map(|max| (used_tokens / max * 100.).min(100.));
        Self {
            used_tokens,
            max_tokens,
            used_percentage,
            auto_compact_threshold: threshold,
        }
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|n| n.is_finite())
}

fn ms(value: Option<&Value>) -> Option<i64> {
    timestamp_ms(value.and_then(Value::as_str))
}

/// `latestProviderTurnTokenUsage`: the newest report among the active provider thread's turns,
/// else a native fork's usage carried from its source.
fn latest_token_usage<'a>(
    detail: &'a ThreadDetail,
    provider_thread: Option<&'a Value>,
) -> Option<&'a Value> {
    let mut latest: Option<&Value> = None;
    for turn in &detail.entities.provider_turns {
        let Some(usage) = turn.get("tokenUsage").filter(|u| !u.is_null()) else {
            continue;
        };
        if let Some(thread) = provider_thread
            && turn.get("providerThreadId") != thread.get("id")
        {
            continue;
        }
        if latest.is_none_or(|l| ms(usage.get("updatedAt")) >= ms(l.get("updatedAt"))) {
            latest = Some(usage);
        }
    }
    let carried =
        provider_thread.is_some_and(|t| t.get("contextUsage").is_some_and(|u| !u.is_null()));
    if latest.is_some() || carried {
        return latest;
    }
    let thread = &detail.thread;
    let forked = thread.get("forkedFrom")?;
    if str_field(forked, "type") != Some("run") {
        return None;
    }
    detail
        .entities
        .context_transfers
        .iter()
        .find(|transfer| {
            str_field(transfer, "type") == Some("fork")
                && transfer.get("targetThreadId") == thread.get("id")
                && transfer.get("sourceThreadId") == forked.get("threadId")
                && transfer.pointer("/sourcePoint/runId") == forked.get("runId")
                && transfer.get("sourceProviderInstanceId")
                    == thread.pointer("/modelSelection/instanceId")
                && (str_field(transfer, "status") == Some("pending")
                    || transfer
                        .pointer("/resolution/strategy")
                        .and_then(Value::as_str)
                        == Some("native_fork"))
        })
        .and_then(|transfer| transfer.get("sourceTokenUsage").filter(|u| !u.is_null()))
}

/// `deriveLatestContextWindowSnapshot` for the loaded thread.
pub fn context_window(detail: &ThreadDetail) -> Option<ContextWindow> {
    let active = detail.thread.get("activeProviderThreadId");
    let provider_thread = detail
        .entities
        .provider_threads
        .iter()
        .find(|t| active.is_some() && t.get("id") == active);
    let live = latest_token_usage(detail, provider_thread);
    let provider_usage = provider_thread
        .and_then(|t| t.get("contextUsage"))
        .filter(|u| !u.is_null());
    // A retired provider thread's items say nothing about the active conversation.
    let current = |item: &&crate::model::thread::TurnItem| {
        item.kind == "compaction"
            && !(provider_thread.is_some()
                && item
                    .raw
                    .get("providerThreadId")
                    .is_some_and(|id| !id.is_null())
                && item.raw.get("providerThreadId") != provider_thread.and_then(|t| t.get("id")))
    };
    let compaction = |item: &crate::model::thread::TurnItem, max: Option<f64>| {
        let used = number(item.raw.get("afterTokenCount")).filter(|n| *n >= 0.)?;
        Some(ContextWindow::new(used, max, None))
    };
    let usage_at = match live {
        Some(live) => ms(live.get("updatedAt")),
        None if provider_usage.is_some() => provider_thread.and_then(|t| ms(t.get("updatedAt"))),
        None => None,
    };
    if let Some(item) = detail
        .items
        .iter()
        .filter(current)
        .rfind(|item| item.status == "completed")
    {
        let compacted_at =
            ms(item.raw.get("completedAt")).or_else(|| ms(item.raw.get("updatedAt")));
        // Usage reported before the compaction describes the context it discarded.
        if usage_at.is_none() || compacted_at > usage_at {
            let max = live
                .and_then(|l| number(l.get("maxTokens")))
                .or_else(|| provider_usage.and_then(|u| number(u.get("maxTokens"))));
            return compaction(item, max);
        }
    }
    if let Some(live) = live {
        return Some(ContextWindow::new(
            number(live.get("usedTokens")).unwrap_or(0.).max(0.),
            number(live.get("maxTokens")),
            number(live.get("autoCompactThreshold")),
        ));
    }
    if let Some(usage) = provider_usage
        && provider_thread.is_some_and(|t| t.get("updatedAt").is_some())
    {
        return Some(ContextWindow::new(
            number(usage.get("usedTokens")).unwrap_or(0.),
            number(usage.get("maxTokens")),
            number(usage.get("autoCompactThreshold")),
        ));
    }
    detail
        .items
        .iter()
        .filter(current)
        .rev()
        .find_map(|item| compaction(item, None))
}

/// `formatContextWindowTokens`.
pub fn format_tokens(value: f64) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let trim = |s: String| s.strip_suffix(".0").map(str::to_owned).unwrap_or(s);
    if value < 1_000. {
        format!("{}", value.round())
    } else if value < 10_000. {
        format!("{}k", trim(format!("{:.1}", value / 1_000.)))
    } else if value < 999_500. {
        format!("{}k", (value / 1_000.).round())
    } else {
        format!("{}m", trim(format!("{:.1}", value / 1_000_000.)))
    }
}

/// `toLocaleString` for whole token counts.
fn grouped(value: f64) -> String {
    crate::i18n::number(value.max(0.).round() as u64)
}

/// `ThreadDetailsContext`'s row: the bar fills as context is used; the tick marks
/// auto-compaction.
pub fn context_row(usage: &ContextWindow) -> UsageRow {
    let max = usage.max_tokens.filter(|m| *m > 0.);
    let used = max
        .and(usage.used_percentage)
        .map(|p| p.clamp(0., 100.).round());
    let threshold = usage.auto_compact_threshold;
    let tick = match (max, threshold) {
        (Some(max), Some(t)) if t > 0. && t < max => Some(t / max * 100.),
        _ => None,
    };
    let used_tokens = format_tokens(usage.used_tokens);
    let mut tooltip = vec![Line::strong(match used {
        Some(used) => t_with("Context: {used}% used", &[("used", &used.to_string())]),
        None => t_with("Context: {usedTokens} tokens used", &[("usedTokens", &used_tokens)]),
    })];
    if let Some(max) = max {
        tooltip.push(Line::muted(t_with(
            "{used} of {max} tokens",
            &[("used", &grouped(usage.used_tokens)), ("max", &grouped(max))],
        )));
    }
    if let Some(threshold) = threshold.filter(|threshold| *threshold > 0.) {
        tooltip.push(Line::muted(t_with(
            "Compacts automatically at about {tokens} tokens.",
            &[("tokens", &grouped(threshold))],
        )));
    }
    UsageRow {
        fill: used,
        tone: used.and_then(|u| {
            if u >= 90. {
                Some(Tone::Error)
            } else if u >= 80. {
                Some(Tone::Warning)
            } else {
                None
            }
        }),
        tick,
        tooltip,
        muted: true,
        ..UsageRow::new(
            t_ctx("Context", "context window row label"),
            match max {
                Some(max) => format!("{used_tokens} / {}", format_tokens(max)),
                None => used_tokens.clone(),
            },
        )
    }
}

/// `tabular-nums`.
pub fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

fn measure(
    text: &str,
    weight: FontWeight,
    tabular_figures: bool,
    window: &Window,
    cx: &App,
) -> f32 {
    let mut font = font(cx.theme().font_family.clone());
    font.weight = weight;
    if tabular_figures {
        font.features = tabular();
    }
    let run = TextRun {
        len: text.len(),
        font,
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(SharedString::from(text.to_owned()), px(12.), &[run], None)
            .width,
    )
}

fn tooltip(lines: Vec<Line>, opens_usage: bool) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        let lines = lines.clone();
        Tooltip::element(move |_, cx| {
            let theme = cx.theme();
            v_flex()
                .gap(px(2.))
                .children(lines.iter().map(|line| {
                    div()
                        .text_color(if line.strong {
                            theme.foreground
                        } else {
                            theme.muted_foreground
                        })
                        .child(line.text.clone())
                }))
                .when(opens_usage, |d| {
                    d.child(div().text_color(theme.muted_foreground).child(t("Open usage")))
                })
        })
        .build(window, cx)
    }
}

/// The rows on one grid: the label column fits the widest label, the value column the widest
/// value of a row with a bar, and the bars take what is left.
pub fn render(
    id: &'static str,
    rows: Vec<UsageRow>,
    row_width: f32,
    stores: &Stores,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let label_width = rows
        .iter()
        .map(|r| measure(&r.label, FontWeight::NORMAL, false, window, cx))
        .fold(0., f32::max)
        .min(LABEL_MAX)
        .ceil();
    let value_width = rows
        .iter()
        .filter(|r| r.fill.is_some())
        .map(|r| measure(&r.value, FontWeight::MEDIUM, true, window, cx))
        .fold(0., f32::max)
        .ceil();
    let content = row_width - 20.;
    let bar_width = (content - label_width - value_width - GAP * 2.).max(BAR_MIN);
    let fill = super::fill(cx);
    let pressed = if theme.is_dark() {
        white().opacity(0.12)
    } else {
        black().opacity(0.06)
    };
    let track = theme
        .muted_foreground
        .opacity(if theme.is_dark() { 0.2 } else { 0.3 });
    let elements = rows.into_iter().enumerate().map(|(index, row)| {
        let group = SharedString::from(format!("{id}-{index}"));
        let value_color = match row.tone {
            Some(Tone::Error) => extra.error_foreground,
            Some(Tone::Warning) => extra.warning_foreground,
            None if row.fill.is_none() => theme.muted_foreground,
            None => theme.foreground.opacity(0.8),
        };
        let bar = row.fill.map(|fill_percent| {
            let fill_color = match row.tone {
                Some(Tone::Error) => theme.danger,
                Some(Tone::Warning) => extra.warning,
                None if row.muted => theme.muted_foreground,
                None => theme.foreground.opacity(0.8),
            };
            let fill_width = (bar_width * fill_percent as f32 / 100.).max(6.);
            div()
                .relative()
                .flex_none()
                .w(px(bar_width))
                .h(px(3.))
                .rounded_full()
                .bg(track)
                .when(fill_percent > 0., |d| {
                    d.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(px(fill_width.min(bar_width)))
                            .rounded_full()
                            .bg(fill_color),
                    )
                })
                .when_some(row.tick, |d, tick| {
                    let at = (bar_width * tick as f32 / 100.).clamp(0.5, bar_width - 0.5);
                    d.child(
                        div()
                            .absolute()
                            .top(px(-3.))
                            .left(px(at - 0.5))
                            .w(px(1.))
                            .h(px(9.))
                            .bg(theme.foreground.opacity(0.75)),
                    )
                })
        });
        let value: AnyElement = if row.set_up {
            set_up_button(stores, cx)
        } else {
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .font_features(tabular())
                .text_color(value_color)
                .child(row.value.clone())
                .into_any_element()
        };
        let foreground = theme.foreground;
        let opens = row.opens_usage;
        let stores = stores.clone();
        h_flex()
            .id(group.clone())
            .group(group.clone())
            .h(px(ROW_HEIGHT))
            .px(px(10.))
            .gap(px(GAP))
            .rounded(px(8.))
            .tw_xs()
            .hover(move |s| s.bg(fill))
            .when(opens, |r| {
                r.cursor_pointer()
                    .active(move |s| s.bg(pressed))
                    .on_click(move |_, _, cx| stores.navigate(Route::Page(Page::Usage), cx))
            })
            .when(!row.tooltip.is_empty(), |r| {
                r.tooltip(tooltip(row.tooltip.clone(), opens))
            })
            .child(
                div()
                    .id(SharedString::from(format!("{group}-label")))
                    .flex_none()
                    .w(px(label_width))
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .when(opens, |d| {
                        d.group_hover(group.clone(), move |s| s.text_color(foreground))
                    })
                    .child(row.label.clone()),
            )
            .map(|r| match bar {
                Some(bar) => r
                    .child(bar)
                    .child(h_flex().flex_1().min_w_0().justify_end().child(value)),
                None => r.child(h_flex().flex_1().min_w_0().justify_end().child(value)),
            })
            .into_any_element()
    });
    section(vec![v_flex().children(elements).into_any_element()]).into_any_element()
}

/// `UsageAccessRow`'s "Set up": the usage page asks for access first, as its dialog does.
fn set_up_button(stores: &Stores, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let stores = stores.clone();
    let accent = theme.accent;
    div()
        .id("details-usage-set-up")
        .flex_none()
        .h(px(20.))
        .px(px(6.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_1()
        .border_color(theme.input)
        .bg(theme.popover)
        .tw(11., 16.5)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.5)))
        .on_click(move |_, _, cx| stores.navigate(Route::Page(Page::Usage), cx))
        .child(t_ctx("Set up", "allow reading an agent's usage limits"))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{ContextWindow, Tone, context_row, context_window, format_tokens, limit_rows};
    use crate::model::config::ServerConfig;
    use crate::model::thread::ThreadDetail;
    use serde_json::{Value, json};

    fn config(providers: Value, sources: Value) -> ServerConfig {
        let mut config = ServerConfig::default();
        config.apply(&json!({"type": "snapshot", "config": {
            "providers": providers, "usageLimitSources": sources,
        }}));
        config
    }

    fn provider(limits: Value) -> Value {
        json!([{"instanceId": "codex", "driver": "codex", "displayName": "Codex",
            "enabled": true, "installed": true, "status": "ready", "models": [],
            "usageLimits": limits}])
    }

    #[test]
    fn windows_read_as_room_left() {
        let now = crate::model::timestamp_ms(Some("2026-01-04T12:00:00Z")).unwrap();
        let limits = json!({"checkedAt": "2026-01-04T11:00:00Z", "windows": [
            {"id": "s", "kind": "session", "label": "Session", "usedPercent": 92,
             "resetsAt": "2026-01-04T14:00:00Z", "windowDurationMins": 300},
            {"id": "w", "kind": "weekly", "label": "Weekly", "usedPercent": 30},
        ]});
        let rows = limit_rows(
            Some("codex"),
            &config(provider(limits), json!([])),
            now,
            true,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[0].value.as_str(), rows[0].tone),
            ("8%", Some(Tone::Error))
        );
        assert_eq!(rows[0].tick, Some(40.));
        assert!(rows[0].tooltip[2].text.starts_with("Resets in 2h 0m · "));
        assert_eq!((rows[1].value.as_str(), rows[1].tone), ("70%", None));
        assert!(limit_rows(Some("other"), &config(json!([]), json!([])), now, true).is_empty());
    }

    #[test]
    fn notices_and_usage_access_take_one_row() {
        let now = 0;
        let failed = json!({"windows": [], "unavailable": {"reason": "probeFailed"}});
        let rows = limit_rows(
            Some("codex"),
            &config(provider(failed), json!([])),
            now,
            true,
        );
        assert_eq!(rows[0].value, "Unavailable");
        assert_eq!(rows[0].tooltip[0].text, "Could not read limits.");
        let access = json!({"windows": [], "needsUsageAccess": true});
        let rows = limit_rows(
            Some("codex"),
            &config(provider(access), json!([])),
            now,
            true,
        );
        assert!(rows[0].set_up);
        // An HTTP quota account for the instance replaces a notice.
        let quota = json!([{"kind": "http", "id": "h", "quotaAccounts": [{"id": "a",
            "label": "Team", "providerInstanceId": "codex",
            "windows": [{"id": "m", "kind": "monthly", "label": "Monthly", "usedPercent": 50}]}]}]);
        let none = json!({"windows": []});
        let rows = limit_rows(Some("codex"), &config(provider(none), quota), now, true);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tooltip[1].text, "Team");
    }

    #[test]
    fn context_follows_the_newest_report_or_a_later_compaction() {
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "projection": {
            "thread": {"id": "t", "activeProviderThreadId": "pt"},
            "providerThreads": [{"id": "pt", "updatedAt": "2026-01-01T00:00:00Z"}],
            "providerTurns": [
                {"id": "a", "providerThreadId": "pt", "tokenUsage": {"usedTokens": 1000,
                    "maxTokens": 200000, "updatedAt": "2026-01-01T00:01:00Z"}},
                {"id": "b", "providerThreadId": "pt", "tokenUsage": {"usedTokens": 50000,
                    "maxTokens": 200000, "autoCompactThreshold": 180000,
                    "updatedAt": "2026-01-01T00:02:00Z"}},
                {"id": "c", "providerThreadId": "old", "tokenUsage": {"usedTokens": 9,
                    "updatedAt": "2026-01-01T00:09:00Z"}},
            ],
            "visibleTurnItems": [],
        }}));
        let usage = context_window(&detail).unwrap();
        assert_eq!(usage.used_tokens, 50000.);
        let row = context_row(&usage);
        assert_eq!(row.value, "50k / 200k");
        assert_eq!(row.fill, Some(25.));
        assert_eq!(row.tick, Some(90.));
        assert_eq!(row.tooltip[1].text, "50,000 of 200,000 tokens");
        let full = context_row(&ContextWindow::new(190_000., Some(200_000.), None));
        assert_eq!(full.tone, Some(Tone::Error));
        assert!(context_window(&ThreadDetail::default()).is_none());
    }

    #[test]
    fn tokens_format_like_the_web() {
        assert_eq!(format_tokens(999.), "999");
        assert_eq!(format_tokens(1000.), "1k");
        assert_eq!(format_tokens(1260.), "1.3k");
        assert_eq!(format_tokens(54_321.), "54k");
        assert_eq!(format_tokens(999_600.), "1m");
        assert_eq!(format_tokens(1_260_000.), "1.3m");
    }
}
