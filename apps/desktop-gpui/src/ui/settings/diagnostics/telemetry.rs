//! `ResourceTelemetryDiagnostics.tsx`: the resource monitor's footprint, host state and
//! collection health, the resource timeline, the live process tree, and instrumented I/O. The
//! snapshot is the `subscribeResourceTelemetry` stream, subscribed while the page is shown.

use super::{
    Col, TELEMETRY_KEY, Which, bytes, caps, code_tip, col, cpu_time, info, int, list, micro_ghost,
    mono, muted_fill, num, process_name, rate, segmented, signal_actions, some, success, table,
    table_max_height, text, violet,
};
use crate::model::toast::Toast;
use crate::ui::settings::{SettingsView, kit};
use crate::ui::tracked::tracked;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// `HISTORY_WINDOWS`: label, window and bucket in milliseconds.
pub(super) const TIMELINE_WINDOWS: [(&str, u64, u64); 4] = [
    ("5m", 5 * 60_000, 15_000),
    ("15m", 15 * 60_000, 30_000),
    ("30m", 30 * 60_000, 60_000),
    ("1h", 60 * 60_000, 2 * 60_000),
];

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Neutral,
    Default,
    Warning,
    Danger,
}

fn category_label(category: &str) -> &'static str {
    match category {
        "server" => "Server",
        "server-child" => "Backend child",
        "provider-root" => "Provider",
        "terminal-root" => "Terminal",
        "electron-main" => "Electron main",
        "electron-renderer" => "Renderer",
        "electron-gpu" => "GPU",
        "electron-utility" => "Electron utility",
        "resource-monitor" => "Monitor",
        _ => "T3 process",
    }
}

fn category_dot(category: &str, cx: &App) -> Hsla {
    if category == "resource-monitor" {
        crate::theme::extra(cx).warning
    } else if category.starts_with("electron-") {
        info()
    } else if category == "server" {
        violet()
    } else {
        success()
    }
}

fn io_semantics(semantics: &str) -> &'static str {
    match semantics {
        "storage" => "Storage bytes",
        "logical" => "Logical bytes",
        "all-io" => "All I/O bytes",
        _ => "Unavailable",
    }
}

fn state_label(value: &str, yes: &'static str, no: &'static str) -> &'static str {
    match value {
        "true" => yes,
        "false" => no,
        _ => "Unknown",
    }
}

fn status_tone(status: &str) -> Tone {
    match status {
        "healthy" => Tone::Default,
        "starting" | "degraded" => Tone::Warning,
        _ => Tone::Danger,
    }
}

fn identity_key(process: &Value) -> String {
    let identity = process.get("identity").cloned().unwrap_or(Value::Null);
    format!("{}:{}", int(&identity, "pid"), int(&identity, "startTimeMs"))
}

fn pid_of(process: &Value) -> u64 {
    process
        .get("identity")
        .map(|identity| int(identity, "pid"))
        .unwrap_or(0)
}

/// `formatSamplingStatus`.
fn sampling_status(interval_ms: f64) -> String {
    if interval_ms <= 0. {
        return "Sampling on demand".into();
    }
    if interval_ms < 1_000. {
        return format!("Sampling every {} ms", interval_ms.round());
    }
    let seconds = interval_ms / 1_000.;
    let shown = {
        let text = format!("{:.1}", seconds);
        text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
    };
    if seconds == 1. {
        format!("Sampling every {shown} second")
    } else {
        format!("Sampling every {shown} seconds")
    }
}

/// `formatDurationMicros`.
fn duration_micros(value: f64) -> String {
    let trim = |text: String| match text.split_once('.') {
        Some((whole, fraction)) if fraction.chars().all(|c| c == '0') => whole.to_owned(),
        _ => text,
    };
    if value < 1_000. {
        format!("{} µs", value.round())
    } else if value < 1_000_000. {
        format!("{} ms", trim(format!("{:.2}", value / 1_000.)))
    } else {
        format!("{} s", trim(format!("{:.2}", value / 1_000_000.)))
    }
}

/// `visibleResourceTelemetryProcesses`: hides the descendants of collapsed rows, by parent.
fn visible_tree<'a>(
    processes: &'a [Value],
    collapsed: &std::collections::HashSet<String>,
) -> Vec<&'a Value> {
    use std::collections::{HashMap, HashSet};
    let mut children: HashMap<u64, Vec<&Value>> = HashMap::new();
    for process in processes {
        children.entry(int(process, "ppid")).or_default().push(process);
    }
    let mut hidden: HashSet<String> = HashSet::new();
    fn hide(
        pid: u64,
        children: &HashMap<u64, Vec<&Value>>,
        hidden: &mut HashSet<String>,
    ) {
        for child in children.get(&pid).map(Vec::as_slice).unwrap_or_default() {
            // Depth 0 rows are their own roots, e.g. the server launched by the desktop shell.
            if int(child, "depth") == 0 {
                continue;
            }
            if hidden.insert(identity_key(child)) {
                hide(pid_of(child), children, hidden);
            }
        }
    }
    for process in processes {
        if collapsed.contains(&identity_key(process)) {
            hide(pid_of(process), &children, &mut hidden);
        }
    }
    processes
        .iter()
        .filter(|process| !hidden.contains(&identity_key(process)))
        .collect()
}

/// `SourceStatusBadge`.
fn status_badge(label: &str, status: &str, neutral: Option<&str>, cx: &App) -> Div {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let tone = if neutral.is_some() {
        Tone::Neutral
    } else {
        status_tone(status)
    };
    let card = super::card_fill(cx);
    let (border, fill, color, dot) = match tone {
        Tone::Neutral => (
            theme.border.opacity(0.7),
            card.blend(theme.muted.opacity(0.45)),
            theme.muted_foreground,
            theme.muted_foreground.opacity(0.55),
        ),
        Tone::Default => (
            success().opacity(0.25),
            card.blend(success().opacity(0.1)),
            extra.success_foreground,
            success(),
        ),
        Tone::Warning => (
            extra.warning.opacity(0.3),
            card.blend(extra.warning.opacity(0.1)),
            extra.warning_foreground,
            extra.warning,
        ),
        Tone::Danger => (
            theme.danger.opacity(0.3),
            card.blend(theme.danger.opacity(0.1)),
            theme.danger,
            theme.danger,
        ),
    };
    let shown = neutral.unwrap_or(status);
    let words = if label.is_empty() {
        shown.to_owned()
    } else {
        format!("{label} {shown}")
    };
    h_flex()
        .flex_none()
        .gap(px(6.))
        .px(px(10.))
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(fill)
        .tw(10., 14.)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(div().size(px(6.)).rounded_full().bg(dot))
        .child(tracked(words.to_uppercase(), 0.1))
}

/// `IconStat`, with the border the grid's `divide-x divide-y` gives every cell after the first.
#[allow(clippy::too_many_arguments)]
fn icon_stat(
    index: usize,
    icon: Lucide,
    label: &str,
    value: String,
    detail: Option<String>,
    tone: Option<Hsla>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let group = SharedString::from(format!("icon-stat-{index}"));
    let divider = theme.border.opacity(0.55);
    let hover = theme.foreground.opacity(0.65);
    div()
        .group(group.clone())
        .w(relative(1. / 3.))
        .min_w_0()
        .px_5()
        .py_4()
        .when(index > 0, |d| {
            d.border_l_1().border_t_1().border_color(divider)
        })
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .id(SharedString::from(format!("icon-stat-icon-{index}")))
                        .flex_none()
                        .text_color(theme.muted_foreground.opacity(0.55))
                        .group_hover(group, move |s| s.text_color(hover))
                        .child(lucide(icon).size(px(14.))),
                )
                .child(caps(label, 10., theme.muted_foreground.opacity(0.7))),
        )
        .child(
            div()
                .mt(px(10.))
                .truncate()
                .font_family(theme.mono_font_family.clone())
                .tw_2xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tone.unwrap_or(theme.foreground))
                .child(tracked(value, -0.05)),
        )
        .children(detail.map(|detail| {
            div()
                .mt(px(6.))
                .truncate()
                .tw(10., 14.)
                .text_color(theme.muted_foreground.opacity(0.6))
                .child(detail)
        }))
}

fn metric_pair(label: &str, value: String, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .w(relative(0.5))
        .min_w_0()
        .child(caps(label, 10., theme.muted_foreground.opacity(0.45)))
        .child(
            div()
                .truncate()
                .font_family(theme.mono_font_family.clone())
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground.opacity(0.9))
                .child(value),
        )
}

/// `AggregateCard`: one group's process count, CPU, memory and I/O rates.
fn aggregate_card(index: usize, label: &str, accent: Hsla, aggregate: &Value, cx: &App) -> Div {
    let theme = cx.theme();
    let processes = int(aggregate, "processCount");
    div()
        .relative()
        .w(relative(1. / 3.))
        .min_w_0()
        .overflow_hidden()
        .px_5()
        .py_4()
        .when(index > 0, |d| d.border_l_1().border_color(theme.border.opacity(0.6)))
        .child(
            div()
                .absolute()
                .left_5()
                .right_5()
                .top_0()
                .h(px(2.))
                .rounded_full()
                .bg(accent.opacity(accent.a * 0.75)),
        )
        .child(
            h_flex()
                .justify_between()
                .gap_3()
                .child(caps(label, 10., theme.muted_foreground.opacity(0.75)))
                .child(
                    div()
                        .flex_none()
                        .rounded(px(6.))
                        .bg(muted_fill(0.55, cx))
                        .px(px(6.))
                        .py(px(2.))
                        .font_family(theme.mono_font_family.clone())
                        .tw(10., 14.)
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(if processes == 1 {
                            "1 process".to_owned()
                        } else {
                            format!("{processes} processes")
                        }),
                ),
        )
        .child(
            v_flex()
                .mt(px(14.))
                .gap(px(10.))
                .child(
                    h_flex()
                        .gap_4()
                        .child(metric_pair(
                            "CPU",
                            format!("{:.1}%", num(aggregate, "currentCpuPercent")),
                            cx,
                        ))
                        .child(metric_pair(
                            "Memory",
                            bytes(num(aggregate, "currentRssBytes")),
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .gap_4()
                        .child(metric_pair(
                            "Read",
                            rate(num(aggregate, "ioReadBytesPerSecond")),
                            cx,
                        ))
                        .child(metric_pair(
                            "Write",
                            rate(num(aggregate, "ioWriteBytesPerSecond")),
                            cx,
                        )),
                ),
        )
}

/// `DetailRow`.
fn detail_row(first: bool, label: &str, value: String, color: Option<Hsla>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .justify_between()
        .gap_4()
        .py(px(10.))
        .when(!first, |d| d.border_t_1().border_color(theme.border.opacity(0.5)))
        .child(
            div()
                .flex_none()
                .tw_2xs()
                .text_color(theme.muted_foreground.opacity(0.75))
                .child(label.to_owned()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(theme.mono_font_family.clone())
                .tw_2xs()
                .text_color(color.unwrap_or(theme.foreground.opacity(0.85)))
                .child(value),
        )
}

/// `HealthSource`.
fn health_source(first: bool, label: &str, health: &Value, cx: &App) -> Div {
    let theme = cx.theme();
    let status = text(health, "status");
    let error = some(health.get("lastError")).and_then(Value::as_str);
    let browser_only = status == "unavailable" && error.is_some_and(|e| e.contains("'web' mode"));
    h_flex()
        .items_start()
        .justify_between()
        .gap_4()
        .py_3()
        .when(!first, |d| d.border_t_1().border_color(theme.border.opacity(0.5)))
        .child(
            v_flex()
                .min_w_0()
                .child(
                    div()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(label.to_owned()),
                )
                .child(
                    div()
                        .mt_1()
                        .tw(11., 17.875)
                        .text_color(theme.muted_foreground.opacity(0.65))
                        .child(if browser_only {
                            "Available when this page runs inside the desktop app.".to_owned()
                        } else {
                            error.unwrap_or("No reported errors").to_owned()
                        }),
                ),
        )
        .child(status_badge(
            "",
            status,
            browser_only.then_some("Desktop only"),
            cx,
        ))
}

/// A column header of the host and collection card: a 24px icon well and the caps title.
fn column_title(icon: Lucide, title: &str, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .mb_3()
        .gap_2()
        .child(
            div()
                .size(px(24.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(muted_fill(0.6, cx))
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(lucide(icon).size(px(14.))),
        )
        .child(caps(title, 10., theme.muted_foreground.opacity(0.7)))
}

/// `ResourceHistoryChart`: per bucket, average CPU against the window's highest average and
/// read and write bytes against the highest total. Plain quads, painted when the data changes.
fn timeline_chart(buckets: &[Value], cx: &App) -> Div {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let max_cpu = buckets
        .iter()
        .map(|b| num(b, "avgCpuPercent"))
        .fold(1., f64::max);
    let max_io = buckets
        .iter()
        .map(|b| num(b, "ioReadBytes") + num(b, "ioWriteBytes"))
        .fold(1., f64::max);
    // `h-32` less its border and `pt-3 pb-2`.
    let inner = 106.;
    let bar = |value: f64, max: f64, minimum: f64| {
        let percent = if value <= 0. {
            0.
        } else {
            minimum.max(value / max.max(1.) * 100.)
        };
        px(inner * percent as f32 / 100.)
    };
    let (cpu, read, write) = (
        theme.foreground.opacity(0.65),
        info().opacity(0.7),
        extra.warning.opacity(0.8),
    );
    let swatch = |color: Hsla, label: &'static str| {
        h_flex()
            .gap(px(6.))
            .child(div().h(px(6.)).w_3().rounded_full().bg(color))
            .child(label)
    };
    div()
        .border_t_1()
        .border_color(theme.border.opacity(0.6))
        .px_5()
        .py_4()
        .child(
            h_flex()
                .mb_3()
                .flex_wrap()
                .gap_x_4()
                .gap_y_1()
                .tw(10., 14.)
                .text_color(theme.muted_foreground.opacity(0.65))
                .child(swatch(theme.foreground.opacity(0.7), "CPU average"))
                .child(swatch(info().opacity(0.7), "I/O reads"))
                .child(swatch(extra.warning.opacity(0.8), "I/O writes")),
        )
        .child(
            h_flex()
                .h(px(128.))
                .items_end()
                .gap_1()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border.opacity(0.4))
                .bg(muted_fill(0.08, cx))
                .px_2()
                .pt_3()
                .pb_2()
                .children(buckets.iter().enumerate().map(|(index, bucket)| {
                    let label = format!(
                        "CPU avg {:.1}%\nCPU peak {:.1}%\nRead {}\nWrite {}",
                        num(bucket, "avgCpuPercent"),
                        num(bucket, "maxCpuPercent"),
                        bytes(num(bucket, "ioReadBytes")),
                        bytes(num(bucket, "ioWriteBytes")),
                    );
                    let column = |height: Pixels, color: Hsla| {
                        div()
                            .flex_1()
                            .h(height)
                            .rounded_t(px(2.))
                            .bg(color)
                    };
                    h_flex()
                        .id(SharedString::from(format!("timeline-bucket-{index}")))
                        .h_full()
                        .min_w(px(4.))
                        .flex_1()
                        .items_end()
                        .gap(px(1.))
                        .tooltip(tip(label))
                        .child(column(bar(num(bucket, "avgCpuPercent"), max_cpu, 2.), cpu))
                        .child(column(bar(num(bucket, "ioReadBytes"), max_io, 1.), read))
                        .child(column(bar(num(bucket, "ioWriteBytes"), max_io, 1.), write))
                })),
        )
}

impl SettingsView {
    fn telemetry(&self, cx: &App) -> Option<Value> {
        self.stores
            .streams
            .read(cx)
            .items
            .get(TELEMETRY_KEY)
            .filter(|item| item.get("groups").is_some())
            .cloned()
    }

    fn pick_timeline_window(&mut self, index: usize, cx: &mut Context<Self>) {
        let state = &mut self.panes.diagnostics;
        if state.timeline_window == index {
            return;
        }
        state.timeline_window = index;
        state.timeline.reset();
        self.fetch_diagnostics(Which::Timeline, cx);
    }

    /// `retryCollector`: restarts the native monitor, then reads the timeline again.
    fn retry_monitor(&mut self, cx: &mut Context<Self>) {
        if !self.panes.access.can("environment:maintain") || !self.panes.access.can("diagnostics:read")
        {
            return;
        }
        self.panes.diagnostics.retrying = true;
        let reply = self
            .stores
            .client
            .call_with_reply("server.retryResourceTelemetry", json!({}));
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.panes.diagnostics.retrying = false;
                match result {
                    Ok(result) => {
                        if let Some(snapshot) = result.get("snapshot").cloned() {
                            this.stores.streams.update(cx, |store, cx| {
                                store.items.insert(TELEMETRY_KEY.into(), snapshot);
                                cx.notify();
                            });
                        }
                        this.fetch_diagnostics(Which::Timeline, cx);
                    }
                    Err(error) => {
                        this.stores.show_toast(
                        Toast::error("Could not restart resource monitor").error_description(
                            if error.is_empty() {
                                "The resource monitor retry failed.".to_owned()
                            } else {
                                error
                            },
                        ),
                        cx,
                    );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn signal_tree_process(
        &mut self,
        process: Value,
        signal: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.panes.access.can("environment:maintain") {
            return;
        }
        let key = identity_key(&process);
        if !self.panes.diagnostics.signaling_tree.insert(key.clone()) {
            return;
        }
        cx.notify();
        let pid = pid_of(&process);
        let view = cx.entity().downgrade();
        let send = move |_: &mut Window, cx: &mut App| {
            let (process, key) = (process.clone(), key.clone());
            let _ = view.update(cx, |this, cx| {
                this.panes.diagnostics.signaling_tree.insert(key);
                this.send_tree_signal(process, signal, cx)
            });
        };
        if signal != "SIGKILL" {
            send(window, cx);
            return;
        }
        self.confirm_signal(pid, Rc::new(send), window, cx);
    }

    fn send_tree_signal(&mut self, process: Value, signal: &'static str, cx: &mut Context<Self>) {
        let key = identity_key(&process);
        if !self.panes.access.can("environment:maintain") {
            self.panes.diagnostics.signaling_tree.remove(&key);
            cx.notify();
            return;
        }
        let identity = process.get("identity").cloned().unwrap_or(Value::Null);
        let pid = int(&identity, "pid");
        let reply = self.stores.client.call_with_reply(
            "server.signalProcess",
            json!({"pid": pid, "startTimeMs": int(&identity, "startTimeMs"), "signal": signal}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.panes.diagnostics.signaling_tree.remove(&key);
                let title = format!("Could not send {signal}");
                match result {
                    Err(error) => {
                        this.stores.show_toast(
                        Toast::error(title).error_description(if error.is_empty() {
                            format!("Failed to send {signal}.")
                        } else {
                            error
                        }),
                        cx,
                    );
                    }
                    Ok(result) if result.get("signaled") != Some(&json!(true)) => {
                        let message = some(result.get("message"))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                format!("Failed to send {signal} to process {pid}.")
                            });
                        this.stores
                            .show_toast(Toast::error(title).description(message), cx);
                    }
                    Ok(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_resource_telemetry(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let snapshot = self.telemetry(cx);
        let snapshot = snapshot.as_ref();
        let all = snapshot.and_then(|s| s.pointer("/groups/allT3"));
        let dots = |v: Option<String>| v.unwrap_or_else(|| "...".into());
        let state = &self.panes.diagnostics;

        // Resource monitor.
        let refresh = {
            let view = cx.entity().downgrade();
            micro_ghost("refresh-telemetry", Lucide::RefreshCw, cx)
                .tooltip(tip("Refresh telemetry snapshot"))
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, _| {
                        this.stores.client.unsubscribe(TELEMETRY_KEY);
                        this.stores
                            .client
                            .subscribe(TELEMETRY_KEY, super::TELEMETRY_TAG, json!({}));
                    });
                })
        };
        let sampled = snapshot
            .and_then(|s| s.get("readAt"))
            .and_then(Value::as_str)
            .and_then(super::elapsed);
        let mono_family = theme.mono_font_family.clone();
        let last_sample = match sampled {
            None => div()
                .tw_2xs()
                .text_color(theme.muted_foreground.opacity(0.55))
                .child("Waiting for sample")
                .into_any_element(),
            Some((value, suffix)) => h_flex()
                .tw_2xs()
                .text_color(theme.muted_foreground.opacity(0.6))
                .child("Updated\u{a0}")
                .child(div().font_family(mono_family).child(value))
                .when(suffix, |d| d.child("\u{a0}ago"))
                .into_any_element(),
        };
        let monitor_header = h_flex()
            .gap_2()
            .children(snapshot.map(|s| {
                status_badge(
                    "Native",
                    s.pointer("/health/native/status")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    None,
                    cx,
                )
            }))
            .child(last_sample)
            .child(refresh);
        let interval = snapshot.map(|s| num(s, "sampleIntervalMs"));
        let write_rate = all.map(|a| num(a, "ioWriteBytesPerSecond"));
        let speed_limit = snapshot.and_then(|s| some(s.get("speedLimitPercent")).and_then(Value::as_f64));
        let strip = h_flex()
            .justify_between()
            .gap_3()
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .bg(linear_gradient(
                90.,
                linear_color_stop(muted_fill(0.45, cx), 0.),
                linear_color_stop(super::card_fill(cx), 1.),
            ))
            .px_5()
            .py_4()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(caps("T3 system footprint", 10., theme.muted_foreground.opacity(0.7)))
                    .child(
                        div()
                            .mt_1()
                            .max_w(px(576.))
                            .tw(12., 19.5)
                            .text_color(theme.muted_foreground)
                            .child("Live native counters for the server, providers, terminals, desktop processes, and the monitor itself."),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .tw(10., 14.)
                    .text_color(theme.muted_foreground.opacity(0.65))
                    .child(div().size(px(6.)).rounded_full().bg(
                        if interval.is_some_and(|i| i > 0.) {
                            success()
                        } else {
                            theme.muted_foreground.opacity(0.55)
                        },
                    ))
                    .child(match interval {
                        Some(interval) => sampling_status(interval),
                        None => "Sampling every ...".into(),
                    }),
            );
        let stats = vec![
            icon_stat(
                0,
                Lucide::Cpu,
                "Current CPU",
                dots(all.map(|a| format!("{:.1}%", num(a, "currentCpuPercent")))),
                all.map(|a| format!("{} observed CPU time", cpu_time(num(a, "cpuTimeMs") / 1_000.))),
                None,
                cx,
            ),
            icon_stat(
                1,
                Lucide::MemoryStick,
                "Resident memory",
                dots(all.map(|a| bytes(num(a, "currentRssBytes")))),
                all.map(|a| format!("{} combined process peaks", bytes(num(a, "peakRssBytes")))),
                None,
                cx,
            ),
            icon_stat(
                2,
                Lucide::Activity,
                "Process count",
                dots(all.map(|a| int(a, "processCount").to_string())),
                all.map(|a| {
                    let (starts, exits) = (int(a, "processStarts"), int(a, "processExits"));
                    format!(
                        "{starts} {} · {exits} {}",
                        if starts == 1 { "start" } else { "starts" },
                        if exits == 1 { "exit" } else { "exits" }
                    )
                }),
                None,
                cx,
            ),
            icon_stat(
                3,
                Lucide::HardDrive,
                "Read throughput",
                dots(all.map(|a| rate(num(a, "ioReadBytesPerSecond")))),
                all.map(|a| format!("{} observed", bytes(num(a, "ioReadBytes")))),
                None,
                cx,
            ),
            icon_stat(
                4,
                Lucide::Database,
                "Write throughput",
                dots(all.map(|a| rate(num(a, "ioWriteBytesPerSecond")))),
                all.map(|a| format!("{} observed", bytes(num(a, "ioWriteBytes")))),
                match write_rate {
                    Some(rate) if rate >= 10. * 1_048_576. => Some(theme.danger),
                    Some(rate) if rate >= 1_048_576. => Some(extra.warning_foreground),
                    _ => None,
                },
                cx,
            ),
            icon_stat(
                5,
                Lucide::Gauge,
                "CPU speed limit",
                dots(snapshot.map(|_| match speed_limit {
                    Some(limit) => format!("{limit:.0}%"),
                    None => "Unknown".into(),
                })),
                snapshot.map(|s| {
                    format!(
                        "{} thermal state",
                        s.pointer("/power/thermalState")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                    )
                }),
                speed_limit.filter(|l| *l < 80.).map(|_| extra.warning_foreground),
                cx,
            ),
        ];
        let mut stats = stats.into_iter();
        let grid = v_flex()
            .child(h_flex().items_start().children(stats.by_ref().take(3)))
            .child(h_flex().items_start().children(stats));
        let aggregates = snapshot.map(|s| {
            let group = |key: &str| s.pointer(&format!("/groups/{key}")).cloned().unwrap_or(Value::Null);
            h_flex()
                .items_start()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .bg(muted_fill(0.1, cx))
                .child(aggregate_card(0, "Backend + agents", success().opacity(0.8), &group("backend"), cx))
                .child(aggregate_card(1, "Desktop", info().opacity(0.8), &group("electron"), cx))
                .child(aggregate_card(2, "Monitor overhead", extra.warning.opacity(0.8), &group("monitor"), cx))
        });
        let monitor = kit::section("Resource monitor")
            .icon(lucide(Lucide::Activity).size(px(16.)).text_color(theme.muted_foreground))
            .header_action(monitor_header)
            .child(
                v_flex()
                    .rounded(px(11.))
                    .overflow_hidden()
                    .child(strip)
                    .child(grid)
                    .children(aggregates),
            )
            .into_any_element();

        // Host & collection.
        let native_status = snapshot
            .and_then(|s| s.pointer("/health/native/status"))
            .and_then(Value::as_str);
        let needs_retry = matches!(native_status, Some("degraded" | "unavailable" | "stopped"));
        let retry = needs_retry.then(|| {
            let view = cx.entity().downgrade();
            let retrying = state.retrying;
            kit::outline_button_xs("retry-monitor", Some(Lucide::RefreshCw), "Retry monitor", !retrying, cx)
                .when(!retrying, |d| {
                    d.on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.retry_monitor(cx));
                    })
                })
        });
        let power = snapshot.and_then(|s| s.get("power")).cloned().unwrap_or(Value::Null);
        let has_power = snapshot.is_some()
            && ["onBattery", "lowPowerMode", "idle", "locked", "thermalState"]
                .iter()
                .any(|key| text(&power, key) != "unknown" && !text(&power, key).is_empty());
        let host_rows: Vec<AnyElement> = if has_power {
            let idle_seconds = power.get("idleSeconds").and_then(Value::as_f64);
            let thermal = text(&power, "thermalState").to_owned();
            vec![
                detail_row(true, "Power source", state_label(text(&power, "onBattery"), "Battery", "External power").into(), None, cx),
                detail_row(false, "Low power mode", state_label(text(&power, "lowPowerMode"), "Enabled", "Disabled").into(), None, cx),
                detail_row(
                    false,
                    "Idle",
                    format!(
                        "{}{}",
                        state_label(text(&power, "idle"), "Idle", "Active"),
                        idle_seconds.map(|s| format!(" · {}s", s.round())).unwrap_or_default()
                    ),
                    None,
                    cx,
                ),
                detail_row(
                    false,
                    "Session",
                    if power.get("suspended") == Some(&json!(true)) {
                        "Suspended".into()
                    } else {
                        state_label(text(&power, "locked"), "Locked", "Unlocked").into()
                    },
                    None,
                    cx,
                ),
                detail_row(
                    false,
                    "Thermal",
                    thermal.clone(),
                    matches!(thermal.as_str(), "serious" | "critical").then_some(theme.danger),
                    cx,
                ),
            ]
            .into_iter()
            .map(IntoElement::into_any_element)
            .collect()
        } else {
            vec![
                v_flex()
                    .rounded(px(12.))
                    .border_1()
                    .border_dashed()
                    .border_color(theme.border.opacity(0.7))
                    .bg(muted_fill(0.2, cx))
                    .px_4()
                    .py_5()
                    .child(
                        div()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("Desktop host signals not connected"),
                    )
                    .child(
                        div()
                            .mt(px(6.))
                            .max_w(px(384.))
                            .tw(11., 17.875)
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child("Power, idle, lock, and thermal state are supplied by the desktop host. Process telemetry remains fully active in this browser session."),
                    )
                    .into_any_element(),
            ]
        };
        let health_rows: Vec<AnyElement> = match snapshot.and_then(|s| s.get("health")) {
            Some(health) => {
                let sidecar = match some(health.get("sidecarVersion")).and_then(Value::as_str) {
                    Some(version) => format!(
                        "{version}{}",
                        some(health.get("sidecarPid"))
                            .and_then(Value::as_u64)
                            .map(|pid| format!(" · PID {pid}"))
                            .unwrap_or_default()
                    ),
                    None => "Unavailable".into(),
                };
                let inaccessible = int(health, "inaccessibleProcessCount");
                vec![
                    health_source(true, "Native process monitor", health.get("native").unwrap_or(&Value::Null), cx).into_any_element(),
                    health_source(false, "Electron main process", health.get("desktop").unwrap_or(&Value::Null), cx).into_any_element(),
                    detail_row(false, "Collection time", duration_micros(num(health, "collectionDurationMicros")), None, cx).into_any_element(),
                    detail_row(
                        false,
                        "Process scan",
                        format!(
                            "{}/{} retained",
                            int(health, "retainedProcessCount"),
                            int(health, "scannedProcessCount")
                        ),
                        None,
                        cx,
                    )
                    .into_any_element(),
                    detail_row(
                        false,
                        "Inaccessible",
                        inaccessible.to_string(),
                        (inaccessible > 0).then_some(extra.warning_foreground),
                        cx,
                    )
                    .into_any_element(),
                    detail_row(false, "Sidecar", sidecar, None, cx).into_any_element(),
                    detail_row(false, "Restarts", int(health, "restartCount").to_string(), None, cx).into_any_element(),
                ]
            }
            None => vec![
                div()
                    .py_4()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child("Waiting for collector health.")
                    .into_any_element(),
            ],
        };
        let host = kit::section("Host & collection")
            .icon(lucide(Lucide::Gauge).size(px(16.)).text_color(theme.muted_foreground))
            .when_some(retry, |s, retry| s.header_action(retry))
            .child(
                h_flex()
                    .items_start()
                    .rounded(px(11.))
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .w(relative(0.5))
                            .px_5()
                            .py_4()
                            .child(column_title(Lucide::Battery, "Host state", cx))
                            .children(host_rows),
                    )
                    .child(
                        v_flex()
                            .w(relative(0.5))
                            .border_l_1()
                            .border_color(theme.border.opacity(0.6))
                            .px_5()
                            .py_4()
                            .child(column_title(Lucide::Gauge, "Collection health", cx))
                            .children(health_rows),
                    ),
            )
            .into_any_element();

        // Resource timeline.
        let history = state.timeline.data.clone();
        let history = history.as_ref();
        let labels: Vec<&'static str> = TIMELINE_WINDOWS.iter().map(|w| w.0).collect();
        let (window_view, refresh_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let timeline_refresh = micro_ghost("refresh-timeline", Lucide::RefreshCw, cx)
            .when(state.timeline.pending, |d| d.opacity(0.64))
            .when(!state.timeline.pending, |d| {
                d.on_click(move |_, _, cx| {
                    let _ = refresh_view
                        .update(cx, |this, cx| this.fetch_diagnostics(Which::Timeline, cx));
                })
            });
        let timeline_header = h_flex()
            .gap_2()
            .child(segmented(
                "resource-history-period",
                &labels,
                state.timeline_window,
                move |index, _, cx| {
                    let _ = window_view.update(cx, |this, cx| this.pick_timeline_window(index, cx));
                },
                cx,
            ))
            .child(timeline_refresh);
        let timeline_error = state.timeline.error.clone().map(|error| {
            h_flex()
                .items_start()
                .gap_2()
                .border_b_1()
                .border_color(theme.danger.opacity(0.2))
                .bg(super::card_fill(cx).blend(theme.danger.opacity(0.05)))
                .px_5()
                .py_3()
                .tw_xs()
                .text_color(theme.danger)
                .child(lucide(Lucide::TriangleAlert).size(px(14.)).flex_none())
                .child(error)
        });
        let summaries = list(history, "topProcesses");
        let summary_rows: Vec<Vec<AnyElement>> = summaries
            .iter()
            .map(|process| {
                let name = if text(process, "name").is_empty() {
                    text(process, "command")
                } else {
                    text(process, "name")
                };
                let full = if text(process, "command").is_empty() {
                    text(process, "name")
                } else {
                    text(process, "command")
                };
                vec![
                    div()
                        .id(SharedString::from(format!("summary-name-{}", identity_key(process))))
                        .w_full()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .tooltip(code_tip(full.to_owned()))
                        .child(name.to_owned())
                        .into_any_element(),
                    div()
                        .truncate()
                        .tw_2xs()
                        .text_color(theme.muted_foreground)
                        .child(category_label(text(process, "category")))
                        .into_any_element(),
                    mono(cpu_time(num(process, "cpuTimeMs") / 1_000.), None, cx),
                    mono(format!("{:.1}%", num(process, "maxCpuPercent")), None, cx),
                    mono(bytes(num(process, "peakRssBytes")), None, cx),
                    mono(bytes(num(process, "ioReadBytes")), Some(extra.info_foreground), cx),
                    mono(bytes(num(process, "ioWriteBytes")), Some(extra.warning_foreground), cx),
                    mono(int(process, "sampleCount").to_string(), Some(theme.muted_foreground), cx),
                    mono(pid_of(process).to_string(), Some(theme.muted_foreground), cx),
                ]
            })
            .collect();
        let summary_empty = summary_rows.is_empty().then(|| {
            div()
                .px_5()
                .py_5()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child("No retained process samples in this window.")
                .into_any_element()
        });
        let summary_columns: [Col; 9] = [
            col(0.24, false, 20., 16.),
            col(0.11, false, 12., 12.),
            col(0.10, true, 12., 12.),
            col(0.10, true, 12., 12.),
            col(0.11, true, 12., 12.),
            col(0.11, true, 12., 12.),
            col(0.11, true, 12., 12.),
            col(0.07, true, 12., 12.),
            col(0.05, true, 12., 20.),
        ];
        let summary_table = div()
            .border_t_1()
            .border_color(theme.border.opacity(0.6))
            .child(table(
                "timeline-processes",
                1020.,
                10.,
                0.65,
                8.,
                false,
                &summary_columns,
                &["Process", "Category", "CPU Time", "Peak CPU", "Peak Mem", "Read", "Write", "Samples", "PID"],
                summary_rows,
                summary_empty,
                8.,
                Some(px(448.)),
                0.2,
                cx,
            ));
        let timeline = kit::section("Resource timeline")
            .icon(lucide(Lucide::HardDrive).size(px(16.)).text_color(theme.muted_foreground))
            .header_action(timeline_header)
            .child(
                v_flex()
                    .rounded(px(11.))
                    .overflow_hidden()
                    .children(timeline_error)
                    .child(timeline_chart(list(history, "buckets"), cx))
                    .child(summary_table),
            )
            .into_any_element();

        // Live process tree.
        let processes = list(snapshot, "processes").to_vec();
        let visible = visible_tree(&processes, &state.collapsed_tree);
        let can_maintain = self.panes.access.can("environment:maintain");
        let view = cx.entity().downgrade();
        let tree_rows: Vec<Vec<AnyElement>> = visible
            .iter()
            .map(|process| {
                let process = (*process).clone();
                let key = identity_key(&process);
                let category = text(&process, "category").to_owned();
                let depth = int(&process, "depth").min(7) as f32;
                let has_children = !list(Some(&process), "childPids").is_empty();
                let collapsed = state.collapsed_tree.contains(&key);
                let command = text(&process, "command").to_owned();
                let full = if command.is_empty() {
                    text(&process, "name").to_owned()
                } else {
                    command.clone()
                };
                let name = if text(&process, "name").trim().is_empty() {
                    process_name(&command)
                } else {
                    text(&process, "name").to_owned()
                };
                let toggle_view = view.clone();
                let toggle_key = key.clone();
                let name_cell = h_flex()
                    .min_w_0()
                    .gap_2()
                    .pl(px(depth * 10.))
                    .child(if has_children {
                        kit::ghost_icon_button(
                            SharedString::from(format!("tree-toggle-{key}")),
                            if collapsed {
                                Lucide::ChevronRight
                            } else {
                                Lucide::ChevronDown
                            },
                            20.,
                            14.,
                            cx,
                        )
                        .rounded(px(4.))
                        .on_click(move |_, _, cx| {
                            let key = toggle_key.clone();
                            let _ = toggle_view.update(cx, |this, cx| {
                                let collapsed = &mut this.panes.diagnostics.collapsed_tree;
                                if !collapsed.remove(&key) {
                                    collapsed.insert(key);
                                }
                                cx.notify();
                            });
                        })
                        .into_any_element()
                    } else {
                        div().size(px(20.)).flex_none().into_any_element()
                    })
                    .child(
                        div()
                            .size(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(category_dot(&category, cx)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("tree-name-{key}")))
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .tooltip(code_tip(full))
                            .child(name),
                    )
                    .into_any_element();
                let signalable = matches!(
                    category.as_str(),
                    "server-child" | "provider-root" | "terminal-root"
                );
                let actions = if signalable {
                    let signal_view = view.clone();
                    let target = process.clone();
                    signal_actions(
                        format!("tree-signal-{key}"),
                        can_maintain && !state.signaling_tree.contains(&key),
                        Rc::new(move |signal, window, cx| {
                            let target = target.clone();
                            let _ = signal_view.update(cx, |this, cx| {
                                this.signal_tree_process(target, signal, window, cx)
                            });
                        }),
                        cx,
                    )
                } else {
                    div()
                        .tw(10., 14.)
                        .text_color(theme.muted_foreground.opacity(0.35))
                        .child("-")
                        .into_any_element()
                };
                vec![
                    name_cell,
                    div()
                        .truncate()
                        .tw_2xs()
                        .text_color(theme.muted_foreground)
                        .child(category_label(&category))
                        .into_any_element(),
                    mono(format!("{:.1}%", num(&process, "cpuPercent")), None, cx),
                    mono(cpu_time(num(&process, "cpuTimeMs") / 1_000.), None, cx),
                    mono(bytes(num(&process, "residentBytes")), None, cx),
                    mono(rate(num(&process, "ioReadBytesPerSecond")), Some(extra.info_foreground), cx),
                    mono(rate(num(&process, "ioWriteBytesPerSecond")), Some(extra.warning_foreground), cx),
                    mono(bytes(num(&process, "ioReadBytes")), Some(theme.muted_foreground), cx),
                    div()
                        .id(SharedString::from(format!("tree-io-{key}")))
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.muted_foreground)
                        .tooltip(tip(io_semantics(text(&process, "ioSemantics"))))
                        .child(bytes(num(&process, "ioWriteBytes")))
                        .into_any_element(),
                    mono(pid_of(&process).to_string(), Some(theme.muted_foreground), cx),
                    actions,
                ]
            })
            .collect();
        let tree_empty = tree_rows.is_empty().then(|| {
            div()
                .px_5()
                .py_5()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child("Waiting for the native process monitor.")
                .into_any_element()
        });
        let tree_table = div()
            .border_t_1()
            .border_color(theme.border.opacity(0.6))
            .child(table(
                "process-tree",
                1320.,
                10.,
                0.65,
                8.,
                false,
                &[
                    col(0.20, false, 20., 16.),
                    col(0.10, false, 12., 12.),
                    col(0.07, true, 12., 12.),
                    col(0.08, true, 12., 12.),
                    col(0.09, true, 12., 12.),
                    col(0.09, true, 12., 12.),
                    col(0.09, true, 12., 12.),
                    col(0.10, true, 12., 12.),
                    col(0.08, true, 12., 12.),
                    col(0.06, true, 12., 12.),
                    col(0.04, true, 8., 16.),
                ],
                &[
                    "Process", "Category", "CPU", "CPU Time", "Memory", "Read/s", "Write/s",
                    "Read Total", "Write Total", "PID", "Kill",
                ],
                tree_rows,
                tree_empty,
                8.,
                Some(table_max_height(0.68, 768., state.viewport)),
                0.2,
                cx,
            ));
        let identity = snapshot.map(|_| {
            h_flex()
                .tw(10., 14.)
                .text_color(theme.muted_foreground.opacity(0.55))
                .child("Identity:\u{a0}")
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .child("PID + start time"),
                )
        });
        let tree = kit::section("Live process tree")
            .icon(lucide(Lucide::Cpu).size(px(16.)).text_color(theme.muted_foreground))
            .when_some(identity, |s, identity| s.header_action(identity))
            .child(
                div()
                    .rounded(px(11.))
                    .overflow_hidden()
                    .child(tree_table),
            )
            .into_any_element();

        // Instrumented application I/O.
        let entries = snapshot
            .and_then(|s| s.pointer("/attribution/entries"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let attribution_rows: Vec<Vec<AnyElement>> = entries
            .iter()
            .map(|entry| {
                let seconds = format!("{:.2}", num(entry, "durationMs") / 1_000.);
                let seconds = match seconds.split_once('.') {
                    Some((whole, fraction)) if fraction.chars().all(|c| c == '0') => whole.to_owned(),
                    _ => seconds,
                };
                vec![
                    div()
                        .w_full()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(text(entry, "component").to_owned())
                        .into_any_element(),
                    div()
                        .w_full()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(text(entry, "operation").to_owned())
                        .into_any_element(),
                    mono(bytes(num(entry, "logicalReadBytes")), Some(extra.info_foreground), cx),
                    mono(bytes(num(entry, "logicalWriteBytes")), Some(extra.warning_foreground), cx),
                    mono(int(entry, "count").to_string(), None, cx),
                    mono(format!("{seconds}s"), Some(theme.muted_foreground), cx),
                ]
            })
            .collect();
        let attribution_empty = attribution_rows.is_empty().then(|| {
            div()
                .px_5()
                .py_5()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child("No instrumented application I/O has been recorded yet.")
                .into_any_element()
        });
        let attribution = kit::section("Instrumented application I/O")
            .icon(lucide(Lucide::Database).size(px(16.)).text_color(theme.muted_foreground))
            .header_action(
                div()
                    .tw(10., 14.)
                    .text_color(theme.muted_foreground.opacity(0.55))
                    .child("Logical bytes by operation"),
            )
            .child(
                v_flex()
                    .rounded(px(11.))
                    .overflow_hidden()
                    .child(
                        div()
                            .bg(muted_fill(0.15, cx))
                            .px_5()
                            .py_3()
                            .tw(11., 17.875)
                            .text_color(theme.muted_foreground)
                            .child("Native counters identify which process is reading or writing. These application-level counters identify known T3 operations so process spikes can be correlated with specific persistence and logging paths."),
                    )
                    .child(
                        div()
                            .border_t_1()
                            .border_color(theme.border.opacity(0.6))
                            .child(table(
                                "attribution",
                                720.,
                                10.,
                                0.65,
                                8.,
                                false,
                                &[
                                    col(0.22, false, 20., 16.),
                                    col(0.28, false, 12., 12.),
                                    col(0.14, true, 12., 12.),
                                    col(0.14, true, 12., 12.),
                                    col(0.10, true, 12., 12.),
                                    col(0.12, true, 12., 20.),
                                ],
                                &["Component", "Operation", "Logical Read", "Logical Write", "Count", "Time"],
                                attribution_rows,
                                attribution_empty,
                                8.,
                                None,
                                0.2,
                                cx,
                            )),
                    ),
            )
            .into_any_element();
        vec![monitor, host, timeline, tree, attribution]
    }
}

#[cfg(test)]
mod tests {
    use super::{duration_micros, sampling_status, visible_tree};
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn sampling_and_collection_labels_match_the_web() {
        assert_eq!(sampling_status(0.), "Sampling on demand");
        assert_eq!(sampling_status(500.), "Sampling every 500 ms");
        assert_eq!(sampling_status(1_000.), "Sampling every 1 second");
        assert_eq!(sampling_status(2_500.), "Sampling every 2.5 seconds");
        assert_eq!(duration_micros(640.), "640 µs");
        assert_eq!(duration_micros(1_500.), "1.50 ms");
        assert_eq!(duration_micros(2_000_000.), "2 s");
    }

    #[test]
    fn collapsing_a_row_hides_its_descendants_but_not_other_roots() {
        let row = |pid: u64, ppid: u64, depth: u64| {
            json!({"identity": {"pid": pid, "startTimeMs": 1}, "ppid": ppid, "depth": depth})
        };
        let rows = vec![row(1, 0, 0), row(2, 1, 1), row(3, 2, 2), row(4, 1, 0)];
        let collapsed = HashSet::from(["1:1".to_owned()]);
        let pids: Vec<u64> = visible_tree(&rows, &collapsed)
            .iter()
            .map(|p| p["identity"]["pid"].as_u64().unwrap())
            .collect();
        assert_eq!(pids, vec![1, 4]);
    }
}
