//! Diagnostics (`DiagnosticsSettings.tsx`, reached from Maintenance): the resource monitor
//! (`telemetry.rs`), live processes, resource history, the trace summaries and span logs, and
//! the OpenTelemetry export form (`export.rs`). Queries refresh at the web's cadence (the two
//! histories every 5s) only while the page is on screen, and the resource telemetry stream is
//! subscribed only then, so the server samples only while someone looks.

mod export;
mod telemetry;

pub(super) use export::ExportState;

use super::kit;
use crate::i18n::t_jsx;
use crate::i18n::{t, t_ctx, t_ctx_with, t_parts, t_with};
use super::{Pane, SettingsView};
use crate::model::toast::Toast;
use crate::ui::dialog;
use crate::ui::tracked::tracked;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

pub(super) const TELEMETRY_KEY: &str = "settings:resource-telemetry";
pub(super) const TELEMETRY_TAG: &str = "subscribeResourceTelemetry";

/// `RESOURCE_HISTORY_WINDOWS`: label, window and bucket in milliseconds.
const HISTORY_WINDOWS: [(&str, u64, u64); 4] = [
    ("5m", 5 * 60_000, 30_000),
    ("15m", 15 * 60_000, 60_000),
    ("30m", 30 * 60_000, 2 * 60_000),
    ("1h", 60 * 60_000, 5 * 60_000),
];

/// `processResourceHistory` and `resourceTelemetryHistory` refresh every 5s while shown.
const REFRESH: Duration = Duration::from_secs(5);

/// One `useEnvironmentQuery`: the last answer, the last failure, and whether a read is out.
#[derive(Default)]
pub(super) struct Query {
    pub data: Option<Value>,
    pub error: Option<String>,
    pub pending: bool,
    seq: u64,
}

impl Query {
    fn start(&mut self) -> u64 {
        self.pending = true;
        self.seq += 1;
        self.seq
    }

    fn finish(&mut self, seq: u64, result: Result<Value, String>) {
        if seq != self.seq {
            return;
        }
        self.pending = false;
        match result {
            Ok(value) => {
                self.data = Some(value);
                self.error = None;
            }
            Err(error) => self.error = Some(crate::model::vcs::error_message(&error)),
        }
    }

    /// A different input is a different query: nothing to show until it answers.
    fn reset(&mut self) {
        self.data = None;
        self.error = None;
        self.seq += 1;
        self.pending = false;
    }

    fn initial(&self) -> bool {
        self.pending && self.data.is_none()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Which {
    Trace,
    Processes,
    History,
    Timeline,
}

pub(super) struct DiagnosticsState {
    pub trace: Query,
    pub processes: Query,
    pub history: Query,
    pub timeline: Query,
    /// Indexes into `HISTORY_WINDOWS` and `telemetry::TIMELINE_WINDOWS`; both start at 15m.
    pub history_window: usize,
    pub timeline_window: usize,
    pub collapsed: HashSet<u64>,
    pub collapsed_tree: HashSet<String>,
    pub signaling: Option<u64>,
    pub signaling_tree: HashSet<String>,
    pub retrying: bool,
    pub opening_logs: bool,
    pub logs_error: Option<String>,
    /// `ExpandableText`s opened, by row key.
    pub expanded: HashSet<String>,
    /// The trace id whose copy button says "Copied" (`useCopyToClipboard`'s 1.2s).
    pub copied: Option<String>,
    pub export: ExportState,
    /// The window's height, for the tables' `vh` caps.
    pub viewport: Pixels,
    /// The width inside a section's card, for the auto-layout tables.
    pub card_width: f32,
    poll: Option<Task<()>>,
}

impl DiagnosticsState {
    pub fn new(export: ExportState) -> Self {
        Self {
            trace: Query::default(),
            processes: Query::default(),
            history: Query::default(),
            timeline: Query::default(),
            history_window: 1,
            timeline_window: 1,
            collapsed: HashSet::new(),
            collapsed_tree: HashSet::new(),
            signaling: None,
            signaling_tree: HashSet::new(),
            retrying: false,
            opening_logs: false,
            logs_error: None,
            expanded: HashSet::new(),
            copied: None,
            export,
            viewport: px(780.),
            card_width: 718.,
            poll: None,
        }
    }

    fn query(&mut self, which: Which) -> &mut Query {
        match which {
            Which::Trace => &mut self.trace,
            Which::Processes => &mut self.processes,
            Which::History => &mut self.history,
            Which::Timeline => &mut self.timeline,
        }
    }
}

// --- wire values --------------------------------------------------------------------------

pub(super) fn num(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.)
}

pub(super) fn int(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(super) fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(super) fn list<'a>(value: Option<&'a Value>, key: &str) -> &'a [Value] {
    value
        .and_then(|v| v.get(key))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// `Schema.Option` on the wire: `{"_tag": "Some", "value": …}` or `{"_tag": "None"}`.
pub(super) fn some(value: Option<&Value>) -> Option<&Value> {
    let value = value?;
    match value.get("_tag").and_then(Value::as_str) {
        Some("Some") => value.get("value"),
        Some("None") => None,
        _ if value.is_null() => None,
        _ => Some(value),
    }
}

// --- formatting ---------------------------------------------------------------------------

/// `Intl.NumberFormat()`: digits grouped by thousands.
pub(super) fn count(value: u64) -> String {
    crate::i18n::number(value)
}

pub(super) fn bytes(value: f64) -> String {
    super::maintenance::format_bytes(value)
}

pub(super) fn rate(value: f64) -> String {
    format!("{}/s", bytes(value))
}

/// `value.toFixed(digits).replace(/\.0+$/, "")`.
fn fixed_trimmed(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    match text.split_once('.') {
        Some((whole, fraction)) if fraction.chars().all(|c| c == '0') => whole.to_owned(),
        _ => text,
    }
}

/// `formatDiagnosticsDuration`.
pub(super) fn duration(ms: f64) -> String {
    let rounded = ms.round();
    if rounded < 1_000. {
        return format!("{rounded} ms");
    }
    let digits = if ms >= 10_000. { 1 } else { 2 };
    format!("{} s", fixed_trimmed(ms / 1_000., digits))
}

/// `formatCpuTime`: the unit picked after rounding, so 59.97s never reads "60s".
pub(super) fn cpu_time(seconds: f64) -> String {
    let format = |value: f64| fixed_trimmed(value, if value >= 10. { 1 } else { 2 });
    let short = format(seconds);
    if short.parse::<f64>().unwrap_or(0.) < 60. {
        return t_ctx_with("{value}s", "CPU time in seconds", &[("value", &short)]);
    }
    let minutes = format(seconds / 60.);
    if minutes.parse::<f64>().unwrap_or(0.) < 60. {
        return t_ctx_with("{value}m", "CPU time in minutes", &[("value", &minutes)]);
    }
    t_ctx_with("{value}h", "CPU time in hours", &[("value", &fixed_trimmed(seconds / 3_600., 2))])
}

/// `formatProcessName`: the command's first token, without quotes or folders.
pub(super) fn process_name(command: &str) -> String {
    let Some(first) = command.split_whitespace().next() else {
        return command.to_owned();
    };
    let normalized = first.trim_matches(|c| c == '\'' || c == '"');
    normalized
        .split(['/', '\\'])
        .rfind(|segment| !segment.is_empty())
        .unwrap_or(normalized)
        .to_owned()
}

/// `formatShortProcessName`: at most 42 characters.
fn short_process_name(command: &str) -> String {
    let name = process_name(command);
    if name.chars().count() <= 42 {
        return name;
    }
    format!("{}...", name.chars().take(39).collect::<String>())
}

fn shorten_trace_id(trace_id: &str) -> String {
    if trace_id.len() <= 32 {
        return trace_id.to_owned();
    }
    format!("{}...{}", &trace_id[..18], &trace_id[trace_id.len() - 10..])
}

/// `formatRelativeElapsed`: the value and, past a minute, the "ago" that follows it.
pub(super) fn elapsed(iso: &str) -> Option<(String, bool)> {
    let at = chrono::DateTime::parse_from_rfc3339(iso).ok()?;
    let seconds = (chrono::Utc::now() - at.with_timezone(&chrono::Utc))
        .num_seconds()
        .max(0);
    let minutes = seconds / 60;
    Some(match minutes {
        0 => (t("just now"), false),
        1..60 => (t_ctx_with("{count}m", "minutes, abbreviated", &[("count", &crate::i18n::number(minutes))]), true),
        60..1440 => (t_ctx_with("{count}h", "hours, abbreviated", &[("count", &crate::i18n::number(minutes / 60))]), true),
        _ => (t_ctx_with("{count}d", "days, abbreviated", &[("count", &crate::i18n::number(minutes / 1440))]), true),
    })
}

/// `RelativeTimeNoWrap`: `relativeElapsedLabel` ("5m ago") with the spaces kept together.
fn relative_label(iso: &str) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let minutes = (chrono::Utc::now() - at.with_timezone(&chrono::Utc)).num_minutes().max(0);
    let count = |n: i64| crate::i18n::number(n);
    match minutes {
        0 => t("just now"),
        1..60 => t_with("{count}m ago", &[("count", &count(minutes))]),
        60..1440 => t_with("{count}h ago", &[("count", &count(minutes / 60))]),
        _ => t_with("{count}d ago", &[("count", &count(minutes / 1440))]),
    }
    .replace(' ', "\u{a0}")
}

// --- the parts the sections share ----------------------------------------------------------

/// The fixed hues `index.css` keeps out of the theme roles.
pub(super) fn success() -> Hsla {
    rgb(0x00bc7d).into()
}
pub(super) fn info() -> Hsla {
    rgb(0x2b7fff).into()
}
pub(super) fn violet() -> Hsla {
    rgb(0x8e51ff).into()
}

/// A caps word's width at `size` with its `tracking-widest` spacing, from the font's advances.
fn caps_width(word: &str, size: f32, cx: &App) -> f32 {
    let system = cx.text_system();
    let font = Font { weight: FontWeight::SEMIBOLD, ..font(cx.theme().font_family.clone()) };
    let id = system.resolve_font(&font);
    word.chars()
        .map(|c| system.advance(id, px(size), c).map_or(0., |a| f32::from(a.width)) + 0.1 * size)
        .sum()
}

/// `text-right` lines: each line that fits ends at the cell's edge, and one word too long for
/// the cell starts at its other edge and runs past it, as a block's overflowing line does.
fn right_lines(widths: &[f32], space: f32, available: f32) -> Vec<(std::ops::Range<usize>, bool)> {
    let mut lines = Vec::new();
    let (mut start, mut width) = (0, 0.);
    for (index, word) in widths.iter().enumerate() {
        let with = if index == start { *word } else { width + space + word };
        if index > start && with > available {
            lines.push((start..index, width <= available));
            start = index;
            width = *word;
        } else {
            width = with;
        }
    }
    if start < widths.len() {
        lines.push((start..widths.len(), width <= available));
    }
    lines
}

/// Caps that wrap between words, as table headers without `whitespace-nowrap` do. A
/// right-aligned header in a cell of known width breaks its own lines, since a flex line that
/// overflows would run past its start edge instead of its end.
fn wrapping_caps(label: &str, size: f32, color: Hsla, right: bool, available: Option<f32>, cx: &App) -> Div {
    let leading = if size <= 10. { 14. } else { 16. };
    let words: Vec<String> = label.split(' ').map(str::to_uppercase).collect();
    let last = words.len().saturating_sub(1);
    let frame = || h_flex().min_w_0().tw(size, leading).font_weight(FontWeight::SEMIBOLD).text_color(color);
    if let Some(available) = available.filter(|_| right) {
        let widths: Vec<f32> = words.iter().map(|w| caps_width(w, size, cx)).collect();
        let space = caps_width(" ", size, cx);
        return v_flex().min_w_0().children(right_lines(&widths, space, available).into_iter().map(|(range, fits)| {
            let end = range.end;
            frame()
                .when(fits, |d| d.justify_end())
                .children(words[range.clone()].iter().enumerate().map(|(offset, word)| {
                    let index = range.start + offset;
                    tracked(if index + 1 < end && index < last { format!("{word} ") } else { word.clone() }, 0.1)
                }))
        }));
    }
    frame()
        .flex_wrap()
        .when(right, |d| d.justify_end())
        .children(words.into_iter().enumerate().map(move |(index, word)| {
            tracked(if index < last { format!("{word} ") } else { word }, 0.1)
        }))
}

/// `text-2xs`/`text-3xs font-semibold uppercase tracking-widest`.
pub(super) fn caps(label: &str, size: f32, color: Hsla) -> Div {
    let leading = if size <= 10. { 14. } else { 16. };
    div()
        .min_w_0()
        .overflow_hidden()
        .tw(size, leading)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(tracked(label.to_uppercase(), 0.1))
}

/// `SharedTooltipTrigger variant="code"`: mono 11px, up to 480px wide.
pub(super) fn code_tip(
    label: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label: SharedString = label.into();
    move |window, cx| {
        let label = label.clone();
        gpui_kit::component::tooltip::Tooltip::element(move |_, cx| {
            div()
                .max_w(px(464.))
                .font_family(cx.theme().mono_font_family.clone())
                .tw(11., 17.875)
                .child(label.clone())
        })
        .build(window, cx)
    }
}

/// `Button size="icon-xs" variant="ghost-muted"` with a `RefreshIcon` that holds still while
/// it reads (no continuous animation), dimmed and inert like the web's disabled button.
pub(super) fn refresh_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    pending: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let button = kit::ghost_icon_button(id, Lucide::RefreshCw, 24., 14., cx).tooltip(tip(label));
    if pending {
        button.opacity(0.64).into_any_element()
    } else {
        button
            .on_click(move |_, window, cx| on_click(window, cx))
            .into_any_element()
    }
}

/// `Button size="icon-micro" variant="ghost"`: 20px, a 12px icon in the foreground color.
pub(super) fn micro_ghost(id: impl Into<ElementId>, icon: Lucide, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    div()
        .id(id.into())
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_color(theme.foreground)
        .hover(move |s| s.bg(accent))
        .child(lucide(icon).size(px(12.)))
}

/// `InlineButton`: underlined on hover, `muted` or `destructive` in tone.
pub(super) fn inline_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    destructive: bool,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (color, hover) = if destructive {
        (theme.danger.opacity(0.8), theme.danger)
    } else {
        (theme.muted_foreground, theme.foreground)
    };
    div()
        .id(id.into())
        .flex_none()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(label.into())
        .map(|d| {
            if enabled {
                d.cursor_pointer()
                    .hover(move |s| s.text_color(hover).underline())
            } else {
                d.opacity(0.64)
            }
        })
}

/// `ToggleGroup variant="segmented"` at its desktop size.
pub(super) fn segmented(
    id: &'static str,
    labels: &[&'static str],
    current: usize,
    pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme().clone();
    let dark = theme.is_dark();
    let pick = Rc::new(pick);
    let group_bg = card_fill(cx).blend(theme.input.opacity(0.4));
    h_flex()
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(8.))
        .bg(group_bg)
        .children(labels.iter().enumerate().map(|(index, label)| {
            let pressed = index == current;
            let pick = pick.clone();
            let hover = if dark {
                group_bg.blend(theme.input.opacity(0.32))
            } else {
                group_bg.blend(theme.background.opacity(0.55))
            };
            let foreground = theme.foreground;
            div()
                .id(SharedString::from(format!("{id}-{label}")))
                .h(px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(transparent_black())
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .map(|d| {
                    if pressed {
                        d.bg(if dark {
                            group_bg.blend(theme.input.opacity(0.72))
                        } else {
                            theme.background
                        })
                        .text_color(theme.foreground)
                        .shadow(vec![BoxShadow {
                            color: hsla(0., 0., 0., 0.1),
                            offset: point(px(0.), px(1.)),
                            blur_radius: px(2.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                    } else {
                        d.text_color(theme.muted_foreground)
                            .hover(move |s| s.bg(hover).text_color(foreground))
                    }
                })
                .child(*label)
                .on_click(move |_, window, cx| pick(index, window, cx))
        }))
}

/// The page under a section's card (`bg-background` with `bg-card/40` over it).
pub(super) fn card_fill(cx: &App) -> Hsla {
    cx.theme()
        .background
        .blend(crate::theme::extra(cx).card.opacity(0.4))
}

/// `bg-muted/{n}` over the card.
pub(super) fn muted_fill(alpha: f32, cx: &App) -> Hsla {
    card_fill(cx).blend(cx.theme().muted.opacity(alpha))
}

/// A row of alerts in a card (`AlertTriangleIcon` and the message), one per error.
fn errors(messages: Vec<(String, Hsla)>, cx: &App) -> Option<AnyElement> {
    if messages.is_empty() {
        return None;
    }
    Some(
        v_flex()
            .gap_2()
            .px_5()
            .py_3()
            .tw_xs()
            .text_color(cx.theme().muted_foreground)
            .children(messages.into_iter().map(|(message, color)| {
                h_flex()
                    .items_start()
                    .gap_2()
                    .text_color(color)
                    .child(
                        div()
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .child(lucide(Lucide::TriangleAlert).size(px(14.)).flex_none()),
                    )
                    .child(div().min_w_0().child(message))
            }))
            .into_any_element(),
    )
}

/// `StatBlock`.
fn stat(
    id: &'static str,
    label: &str,
    value: String,
    tooltip: Option<String>,
    tone: Option<Hsla>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (muted, foreground) = (theme.muted_foreground, theme.foreground);
    div()
        .w(relative(0.25))
        .min_w_0()
        .px_5()
        .py_3()
        .child(
            h_flex()
                .min_w_0()
                .gap(px(6.))
                .child(
                    caps(label, 11., muted.opacity(0.7))
                        .font_weight(FontWeight::MEDIUM),
                )
                .children(tooltip.map(|tooltip| {
                    div()
                        .id(SharedString::from(format!("stat-info-{id}")))
                        .size(px(14.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(2.))
                        .cursor_pointer()
                        .text_color(muted.opacity(0.6))
                        .hover(move |s| s.text_color(foreground))
                        .tooltip(tip(tooltip))
                        .child(lucide(Lucide::Info).size(px(12.)))
                })),
        )
        .child(
            div()
                .mt_1()
                .truncate()
                .font_family(theme.mono_font_family.clone())
                .tw_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tone.unwrap_or(foreground))
                .child(value),
        )
}

/// `StatsGrid`: four columns divided by lines that run the grid's height.
fn stats(blocks: Vec<Div>, cx: &App) -> AnyElement {
    let line = cx.theme().border.opacity(0.6);
    let rule = |at: f32| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(at))
            .w(px(1.))
            .bg(line)
    };
    h_flex()
        .relative()
        .items_start()
        .children(blocks)
        .child(rule(0.5))
        .child(rule(0.25))
        .child(rule(0.75))
        .into_any_element()
}

fn empty_rows(label: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .px_5()
        .py_4()
        .tw_xs()
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
        .into_any_element()
}

/// "Checked just now" / "Checked 5m ago" (`DiagnosticsLastChecked`).
fn last_checked(read_at: Option<&str>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let mono = theme.mono_font_family.clone();
    let base = div().tw_2xs().flex_none();
    match read_at.map(elapsed) {
        None => base
            .text_color(muted.opacity(0.5))
            .child(t_jsx("Checking"))
            .into_any_element(),
        Some(None) => base
            .text_color(muted.opacity(0.5))
            .child(t_jsx("Checked unavailable"))
            .into_any_element(),
        Some(Some((value, true))) => h_flex()
            .tw_2xs()
            .flex_none()
            .text_color(muted.opacity(0.6))
            .children(t_parts("Checked <span>{2}</span> ago").into_iter().map(|part| match part {
                crate::i18n::Rich::Text(text) => div().child(text.replace(' ', "\u{a0}")).into_any_element(),
                _ => div().font_family(mono.clone()).child(value.clone()).into_any_element(),
            }))
            .into_any_element(),
        Some(Some((value, false))) => base
            .text_color(muted.opacity(0.6))
            .child(t_with("Checked {time}", &[("time", &value)]))
            .into_any_element(),
    }
}

/// One column of a diagnostics table: its share of a fixed layout (or, for an auto layout,
/// its width), alignment and padding.
#[derive(Clone, Copy)]
pub(super) struct Col {
    pub share: f32,
    pub width: Option<f32>,
    pub right: bool,
    pub pl: f32,
    pub pr: f32,
}

pub(super) const fn col(share: f32, right: bool, pl: f32, pr: f32) -> Col {
    Col {
        share,
        width: None,
        right,
        pl,
        pr,
    }
}

/// What an auto-layout column's cells are set in, for measuring them.
#[derive(Clone, Copy)]
enum Face {
    Medium,
    Sans,
    Mono,
}

/// A column of a `table-auto` table: its header, cell texts, face, and whether it wraps.
struct AutoCol {
    header: String,
    cells: Vec<String>,
    face: Face,
    nowrap: bool,
    pl: f32,
    pr: f32,
}

fn measure(window: &Window, line: &str, face: Face, size: f32, tracking: f32, cx: &App) -> f32 {
    if line.is_empty() {
        return 0.;
    }
    let theme = cx.theme();
    let (family, weight) = match face {
        Face::Medium => (theme.font_family.clone(), FontWeight::MEDIUM),
        Face::Sans => (theme.font_family.clone(), FontWeight::NORMAL),
        Face::Mono => (theme.mono_font_family.clone(), FontWeight::NORMAL),
    };
    let run = TextRun {
        len: line.len(),
        font: Font {
            family,
            weight,
            ..font(theme.font_family.clone())
        },
        color: theme.foreground,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window
        .text_system()
        .shape_line(SharedString::from(line.to_owned()), px(size), &[run], None);
    f32::from(shaped.width) + tracking * size * line.chars().count() as f32
}

/// CSS `table-layout: auto` for a `w-full` table `available` wide: each column's min-content
/// (its longest word, or the whole line when it does not wrap) and max-content, then the spare
/// width shared in proportion. Wider than `available` scrolls.
fn auto_layout(window: &Window, available: f32, columns: &[AutoCol], cx: &App) -> Vec<f32> {
    let sizes: Vec<(f32, f32)> = columns
        .iter()
        .map(|column| {
            let pad = column.pl + column.pr;
            let header = measure(window, &column.header.to_uppercase(), Face::Medium, 11., 0.1, cx);
            let mut min = header;
            let mut max = header;
            for cell in &column.cells {
                let full = measure(window, cell, column.face, 12., 0., cx);
                max = max.max(full);
                min = min.max(if column.nowrap {
                    full
                } else {
                    cell.split_whitespace()
                        .map(|word| measure(window, word, column.face, 12., 0., cx))
                        .fold(0., f32::max)
                });
            }
            (min.ceil() + pad, max.ceil() + pad)
        })
        .collect();
    let (min_total, max_total): (f32, f32) = sizes
        .iter()
        .fold((0., 0.), |(a, b), (min, max)| (a + min, b + max));
    if max_total <= available {
        let spare = available - max_total;
        return sizes
            .iter()
            .map(|(_, max)| max + spare * max / max_total.max(1.))
            .collect();
    }
    if min_total <= available {
        let spare = available - min_total;
        let span = (max_total - min_total).max(1.);
        return sizes
            .iter()
            .map(|(min, max)| min + spare * (max - min) / span)
            .collect();
    }
    sizes.iter().map(|(min, _)| *min).collect()
}

/// An auto-layout table's columns, from `auto_layout`.
fn auto_columns(window: &Window, available: f32, min_width: f32, columns: &[AutoCol], cx: &App) -> (Vec<Col>, f32) {
    let widths = auto_layout(window, available.max(min_width), columns, cx);
    let total = widths.iter().sum::<f32>();
    let cols = columns
        .iter()
        .zip(widths)
        .map(|(column, width)| Col {
            share: 0.,
            width: Some(width),
            right: false,
            pl: column.pl,
            pr: column.pr,
        })
        .collect();
    (cols, total)
}

/// A `table-fixed` table inside a horizontally scrolling `ScrollArea`: the header in the
/// 2xs/3xs caps, rows divided, the body capped at `max_height` and scrolling under it.
#[allow(clippy::too_many_arguments)]
pub(super) fn table(
    id: impl Into<SharedString>,
    min_width: f32,
    header_size: f32,
    header_alpha: f32,
    header_py: f32,
    nowrap: bool,
    columns: &[Col],
    headers: &[String],
    rows: Vec<Vec<AnyElement>>,
    empty: Option<AnyElement>,
    row_py: f32,
    max_height: Option<Pixels>,
    hover_alpha: f32,
    cx: &App,
) -> AnyElement {
    let id: SharedString = id.into();
    let theme = cx.theme().clone();
    let divider = theme.border.opacity(0.5);
    let hover = muted_fill(hover_alpha, cx);
    let header = h_flex()
        .w_full()
        .border_b_1()
        .border_color(theme.border.opacity(0.6))
        .children(columns.iter().zip(headers).map(|(column, label)| {
            div()
                .map(|d| match column.width {
                    Some(width) => d.w(px(width)),
                    None => d.w(relative(column.share)),
                })
                .flex_none()
                .min_w_0()
                .pl(px(column.pl))
                .pr(px(column.pr))
                .py(px(header_py))
                .flex()
                .when(column.right, |d| d.justify_end())
                .child(if nowrap {
                    caps(label, header_size, theme.muted_foreground.opacity(header_alpha))
                } else {
                    wrapping_caps(
                        label,
                        header_size,
                        theme.muted_foreground.opacity(header_alpha),
                        column.right,
                        column.width.map(|width| width - column.pl - column.pr),
                        cx,
                    )
                })
        }));
    let body = v_flex().w_full().children(empty).children(
        rows.into_iter().enumerate().map(|(index, cells)| {
            h_flex()
                .id(SharedString::from(format!("{id}-row-{index}")))
                .w_full()
                .items_start()
                .when(index > 0, |d| d.border_t_1().border_color(divider))
                .hover(move |s| s.bg(hover))
                .children(cells.into_iter().zip(columns).map(|(cell, column)| {
                    div()
                        .map(|d| match column.width {
                            Some(width) => d.w(px(width)),
                            None => d.w(relative(column.share)),
                        })
                        .flex_none()
                        .min_w_0()
                        .pl(px(column.pl))
                        .pr(px(column.pr))
                        .py(px(row_py))
                        .flex()
                        .when(column.right, |d| d.justify_end())
                        .child(cell)
                }))
        }),
    );
    let body = match max_height {
        Some(max) => div()
            .id(SharedString::from(format!("{id}-body")))
            .w_full()
            .max_h(max)
            .overflow_y_scroll()
            .child(body)
            .into_any_element(),
        None => body.into_any_element(),
    };
    div()
        .id(id.clone())
        .w_full()
        .overflow_x_scroll()
        .child(
            v_flex()
                .min_w(px(min_width))
                .w_full()
                .tw_xs()
                .child(header)
                .child(body),
        )
        .into_any_element()
}

/// A mono, tabular cell value.
pub(super) fn mono(value: impl Into<SharedString>, color: Option<Hsla>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .truncate()
        .font_family(theme.mono_font_family.clone())
        .text_color(color.unwrap_or(theme.foreground))
        .child(value.into())
        .into_any_element()
}

/// Sends a signal (`SIGINT` or `SIGKILL`) to a row's process.
pub(super) type SignalHandler = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

/// `ProcessSignalActions`: INT and KILL, as inline buttons.
pub(super) fn signal_actions(
    id: impl Into<SharedString>,
    enabled: bool,
    on_signal: SignalHandler,
    cx: &App,
) -> AnyElement {
    let id: SharedString = id.into();
    h_flex()
        .justify_end()
        .gap(px(6.))
        .children([("SIGINT", "INT", false), ("SIGKILL", "KILL", true)].map(
            |(signal, short, destructive)| {
                let on_signal = on_signal.clone();
                inline_button(
                    SharedString::from(format!("{id}-{short}")),
                    short,
                    destructive,
                    enabled,
                    cx,
                )
                .tooltip(tip(t_with("Send {signal}", &[("signal", signal)])))
                .when(enabled, |d| {
                    d.on_click(move |_, window, cx| on_signal(signal, window, cx))
                })
            },
        ))
        .into_any_element()
}

/// `ExpandableText`: three lines (or `clamp`) until "Show full error" opens the rest.
fn expandable(
    key: String,
    body: &str,
    clamp: usize,
    expand_label: String,
    expanded: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let can_expand = body.chars().count() > 180 || body.contains('\n');
    let view = cx.entity().downgrade();
    let toggle_key = key.clone();
    v_flex()
        .min_w_0()
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .when(!expanded && can_expand, |d| d.line_clamp(clamp))
                .child(body.to_owned()),
        )
        .when(can_expand, |d| {
            d.child(
                h_flex().mt_1().child(
                    inline_button(
                        SharedString::from(format!("expand-{key}")),
                        if expanded { t("Show less") } else { expand_label },
                        false,
                        true,
                        cx,
                    )
                    .on_click(move |_, _, cx| {
                        let key = toggle_key.clone();
                        let _ = view.update(cx, |this, cx| {
                            let expanded = &mut this.panes.diagnostics.expanded;
                            if !expanded.remove(&key) {
                                expanded.insert(key);
                            }
                            cx.notify();
                        });
                    }),
                ),
            )
        })
        .into_any_element()
}

impl SettingsView {
    /// Reads what the page shows and keeps the two histories current while it is on screen.
    pub(super) fn load_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.panes.access.session.is_none() {
            self.load_session(cx);
        }
        for which in [Which::Trace, Which::Processes, Which::History, Which::Timeline] {
            self.fetch_diagnostics(which, cx);
        }
        self.panes.diagnostics.export.load(&self.stores, cx);
        self.ensure_diagnostics_poll(cx);
    }

    pub(super) fn fetch_diagnostics(&mut self, which: Which, cx: &mut Context<Self>) {
        let state = &mut self.panes.diagnostics;
        let (tag, payload) = match which {
            Which::Trace => ("server.getTraceDiagnostics", json!({})),
            Which::Processes => ("server.getProcessDiagnostics", json!({})),
            Which::History => {
                let (_, window, bucket) = HISTORY_WINDOWS[state.history_window];
                (
                    "server.getProcessResourceHistory",
                    json!({"windowMs": window, "bucketMs": bucket}),
                )
            }
            Which::Timeline => {
                let (_, window, bucket) = telemetry::TIMELINE_WINDOWS[state.timeline_window];
                (
                    "server.getResourceTelemetryHistory",
                    json!({"windowMs": window, "bucketMs": bucket}),
                )
            }
        };
        let seq = state.query(which).start();
        let reply = self.stores.client.call_with_reply(tag, payload);
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.panes.diagnostics.query(which).finish(seq, result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ensure_diagnostics_poll(&mut self, cx: &mut Context<Self>) {
        if self.panes.diagnostics.poll.is_some() {
            return;
        }
        self.panes.diagnostics.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                let showing = this
                    .update(cx, |this, cx| {
                        let showing = this.open && this.pane == Pane::Diagnostics;
                        if !showing {
                            this.panes.diagnostics.poll = None;
                            return false;
                        }
                        for which in [Which::History, Which::Timeline] {
                            if !this.panes.diagnostics.query(which).pending {
                                this.fetch_diagnostics(which, cx);
                            }
                        }
                        // "Checked 1m ago" moves on by the minute; this keeps it current.
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !showing {
                    return;
                }
            }
        }));
    }

    fn can_scope(&self, scope: &str) -> bool {
        self.panes.access.can(scope)
    }

    fn pick_history_window(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.panes.diagnostics.history_window == index {
            return;
        }
        self.panes.diagnostics.history_window = index;
        self.panes.diagnostics.history.reset();
        self.fetch_diagnostics(Which::History, cx);
    }

    fn open_logs_folder(&mut self, cx: &mut Context<Self>) {
        let config = &self.stores.config.read(cx).config;
        let Some(path) = config
            .raw
            .pointer("/observability/logsDirectoryPath")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        if !self.can_scope("orchestration:operate") {
            return;
        }
        let available: Vec<String> = config
            .raw
            .get("availableEditors")
            .and_then(Value::as_array)
            .map(|e| e.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let last = self.stores.prefs.read(cx).prefs.last_editor.clone();
        let environment = self.environment_label(cx);
        let state = &mut self.panes.diagnostics;
        state.logs_error = None;
        let Some(editor) = crate::ui::details::preferred_editor(last.as_deref(), &available) else {
            state.logs_error = Some(t_with(
                "No available editor can open {targetPath} in environment {environmentId}.",
                &[("targetPath", &path), ("environmentId", &environment)],
            ));
            cx.notify();
            return;
        };
        state.opening_logs = true;
        let reply = self
            .stores
            .client
            .call_with_reply("shell.openInEditor", json!({"cwd": path, "editor": editor}));
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err(t("Unable to open logs folder.")));
            let _ = this.update(cx, |this, cx| {
                this.panes.diagnostics.opening_logs = false;
                if let Err(error) = result {
                    this.panes.diagnostics.logs_error = Some(crate::model::vcs::error_message(&error));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `signalProcess` for a live process row: SIGKILL asks first, and the server refuses a
    /// pid whose start time no longer matches, so an exited process is never hit by mistake.
    fn signal_live_process(
        &mut self,
        pid: u64,
        signal: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_scope("environment:maintain") || self.panes.diagnostics.signaling.is_some() {
            return;
        }
        let Some(start) = list(self.panes.diagnostics.processes.data.as_ref(), "processes")
            .iter()
            .find(|p| int(p, "pid") == pid)
            .map(|p| int(p, "startTimeMs"))
        else {
            return;
        };
        self.panes.diagnostics.signaling = Some(pid);
        cx.notify();
        let view = cx.entity().downgrade();
        let send = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.send_live_signal(pid, start, signal, cx));
        };
        if signal != "SIGKILL" {
            send(window, cx);
            return;
        }
        self.confirm_signal(pid, Rc::new(send), window, cx);
    }

    /// `dialogs.confirm` for a SIGKILL. Closing it either way clears the pending rows; the
    /// confirm then sends, marking its row again.
    pub(super) fn confirm_signal(
        &mut self,
        pid: u64,
        on_confirm: dialog::Handler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panes.dialog = Some(super::panes::PaneDialog::Confirm(dialog::Confirm {
            title: t_with(
                "Send SIGKILL to process {pid}? This cannot be handled by the process.",
                &[("pid", &pid.to_string())],
            )
            .into(),
            description: None,
            destructive: true,
            on_confirm,
        }));
        self.panes.dialog_focus.focus(window, cx);
        cx.notify();
    }

    fn send_live_signal(
        &mut self,
        pid: u64,
        start: u64,
        signal: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.can_scope("environment:maintain") {
            self.panes.diagnostics.signaling = None;
            cx.notify();
            return;
        }
        self.panes.diagnostics.signaling = Some(pid);
        let reply = self.stores.client.call_with_reply(
            "server.signalProcess",
            json!({"pid": pid, "startTimeMs": start, "signal": signal}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err(t("Not connected")));
            let _ = this.update(cx, |this, cx| {
                this.panes.diagnostics.signaling = None;
                let failed = t_with("Failed to send {signal}.", &[("signal", signal)]);
                match result {
                    Err(error) => {
                        this.stores.show_toast(
                        Toast::error(t_with("Could not send {signal}", &[("signal", signal)])).error_description(
                            if error.is_empty() { failed } else { error },
                        ),
                        cx,
                    );
                    }
                    Ok(result) if result.get("signaled") != Some(&json!(true)) => {
                        let message = some(result.get("message"))
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        this.fetch_diagnostics(Which::Processes, cx);
                        if message
                            .as_deref()
                            .is_some_and(|m| m.contains("not a live descendant"))
                        {
                            this.stores.show_toast(
                                Toast::info(t("Process already exited")).description(t(
                                    "The process is not a child of the T3 Server. It might already have exited.",
                                )),
                                cx,
                            );
                        } else {
                            this.stores.show_toast(
                                Toast::error(t_with("Could not send {signal}", &[("signal", signal)]))
                                    .description(message.unwrap_or(failed)),
                                cx,
                            );
                        }
                    }
                    Ok(_) => this.fetch_diagnostics(Which::Processes, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_trace_id(&mut self, trace_id: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(trace_id.clone()));
        self.panes.diagnostics.copied = Some(trace_id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1_200))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.panes.diagnostics.copied.as_deref() == Some(trace_id.as_str()) {
                    this.panes.diagnostics.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `TraceIdCell`: the shortened id with its full value on hover, and a copy button.
    fn trace_cell(&self, key: &str, trace_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let copied = self.panes.diagnostics.copied.as_deref() == Some(trace_id);
        let id = trace_id.to_owned();
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .id(SharedString::from(format!("trace-{key}")))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_family(theme.mono_font_family.clone())
                    .tw_2xs()
                    .tooltip(code_tip(trace_id.to_owned()))
                    .child(shorten_trace_id(trace_id)),
            )
            .child(
                kit::micro_button(
                    SharedString::from(format!("copy-trace-{key}")),
                    Lucide::Copy,
                    cx,
                )
                .tooltip(tip(if copied { t("Copied") } else { t("Copy full trace ID") }))
                .on_click(cx.listener(move |this, _, _, cx| this.copy_trace_id(id.clone(), cx))),
            )
            .into_any_element()
    }

    pub(super) fn render_diagnostics(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let viewport = window.viewport_size();
        self.panes.diagnostics.viewport = viewport.height;
        // The modal's 40px inset, the 240px nav, the body's and page's gutters, the card border.
        self.panes.diagnostics.card_width =
            (f32::from(viewport.width) - 80. - 240. - 12.).min(1152.) - 48. - 2.;
        let session = &self.panes.access.session;
        let access_note = match session {
            None => Some(t("Checking diagnostics access…")),
            Some(Err(_)) => Some(t("Could not check this connection's access to diagnostics and usage.")),
            Some(Ok(_)) if !self.can_scope("diagnostics:read") => {
                Some(t("This connection does not have access to diagnostics and usage."))
            }
            Some(Ok(_)) => None,
        };
        if let Some(note) = access_note {
            return vec![
                div()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(note)
                    .into_any_element(),
            ];
        }
        let mut sections = self.render_resource_telemetry(cx);
        sections.push(self.render_live_processes(cx));
        sections.push(self.render_resource_history(cx));
        sections.extend(self.render_trace_sections(window, cx));
        sections.push(self.render_telemetry_export(window, cx));
        sections
    }

    fn render_live_processes(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let state = &self.panes.diagnostics;
        let data = state.processes.data.clone();
        let data = data.as_ref();
        let dots = |v: Option<String>| v.unwrap_or_else(|| "...".into());
        let grid = stats(
            vec![
                stat(
                    "children",
                    &t("Child Processes"),
                    dots(data.map(|d| count(int(d, "processCount")))),
                    None,
                    None,
                    cx,
                ),
                stat(
                    "cpu",
                    &t("CPU"),
                    dots(data.map(|d| format!("{:.1}%", num(d, "totalCpuPercent")))),
                    Some(t("Total CPU across live child processes of the current server process. The desktop shell and other parent processes are not included.")),
                    None,
                    cx,
                ),
                stat(
                    "memory",
                    &t("Memory"),
                    dots(data.map(|d| bytes(num(d, "totalRssBytes")))),
                    Some(t("Total resident memory across live child processes of the current server process. The desktop shell and other parent processes are not included.")),
                    None,
                    cx,
                ),
                stat(
                    "server-pid",
                    &t("Server PID"),
                    dots(data.map(|d| int(d, "serverPid").to_string())),
                    None,
                    None,
                    cx,
                ),
            ],
            cx,
        );
        let mut alerts = Vec::new();
        if let Some(message) = some(data.and_then(|d| d.get("error"))).map(|e| text(e, "message"))
        {
            alerts.push((message.to_owned(), theme.danger));
        }
        if let Some(error) = &state.processes.error {
            alerts.push((error.clone(), theme.danger));
        }
        let processes = list(data, "processes").to_vec();
        let visible = visible_process_tree(&processes, &state.collapsed);
        let can_maintain = self.can_scope("environment:maintain");
        let signaling = state.signaling;
        let initial = state.processes.initial();
        let view = cx.entity().downgrade();
        let rows: Vec<Vec<AnyElement>> = visible
            .iter()
            .map(|process| {
                let pid = int(process, "pid");
                let command = text(process, "command").to_owned();
                let depth = int(process, "depth").min(6) as f32;
                let has_children = !list(Some(process), "childPids").is_empty();
                let expanded = !state.collapsed.contains(&pid);
                let toggle = view.clone();
                let name = h_flex()
                    .min_w_0()
                    .gap_2()
                    .pl(px(depth * 10.))
                    .child(if has_children {
                        kit::ghost_icon_button(
                            SharedString::from(format!("proc-toggle-{pid}")),
                            if expanded {
                                Lucide::ChevronDown
                            } else {
                                Lucide::ChevronRight
                            },
                            20.,
                            14.,
                            cx,
                        )
                        .rounded(px(4.))
                        .on_click(move |_, _, cx| {
                            let _ = toggle.update(cx, |this, cx| {
                                let collapsed = &mut this.panes.diagnostics.collapsed;
                                if !collapsed.remove(&pid) {
                                    collapsed.insert(pid);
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
                            .bg(success().opacity(0.8)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("proc-name-{pid}")))
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .tooltip(code_tip(command.clone()))
                            .child(process_name(&command)),
                    )
                    .into_any_element();
                let kind = if int(process, "depth") > 0 {
                    t("Subprocess")
                } else if ["codex", "claude", "opencode", "cursor"].iter().any(|agent| {
                    command
                        .to_lowercase()
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|word| word == *agent)
                }) {
                    t_ctx("Agent", "process type")
                } else {
                    t_ctx("Process", "process type")
                };
                let signal_view = view.clone();
                vec![
                    name,
                    mono(format!("{:.1}%", num(process, "cpuPercent")), None, cx),
                    mono(bytes(num(process, "rssBytes")), None, cx),
                    div()
                        .id(SharedString::from(format!("proc-cmd-{pid}")))
                        .w_full()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .tooltip(code_tip(command.clone()))
                        .child(command.clone())
                        .into_any_element(),
                    mono(pid.to_string(), Some(theme.muted_foreground), cx),
                    div()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(kind)
                        .into_any_element(),
                    signal_actions(
                        format!("proc-signal-{pid}"),
                        can_maintain && signaling != Some(pid),
                        Rc::new(move |signal, window, cx| {
                            let _ = signal_view.update(cx, |this, cx| {
                                this.signal_live_process(pid, signal, window, cx)
                            });
                        }),
                        cx,
                    ),
                ]
            })
            .collect();
        let empty = rows.is_empty().then(|| {
            div()
                .px_5()
                .py_4()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(if initial {
                    t("Loading live processes...")
                } else {
                    t("No live descendant processes found.")
                })
                .into_any_element()
        });
        let table = table(
            "live-processes",
            1040.,
            11.,
            0.7,
            8.,
            false,
            &[
                col(0.24, false, 20., 16.),
                col(0.08, true, 12., 12.),
                col(0.10, true, 12., 12.),
                col(0.33, false, 12., 12.),
                col(0.08, true, 12., 12.),
                col(0.11, false, 12., 12.),
                col(0.06, true, 8., 16.),
            ],
            &[t_jsx("Name"), t_jsx("CPU"), t_jsx("Memory"), t_jsx("Command"), t_jsx("PID"), t_jsx("Type"), t_jsx("Kill")],
            rows,
            empty,
            8.,
            Some(table_max_height(0.64, 704., self.panes.diagnostics.viewport)),
            0.2,
            cx,
        );
        let read_at = data.and_then(|d| d.get("readAt")).and_then(Value::as_str);
        let view = cx.entity().downgrade();
        let header = h_flex()
            .gap(px(6.))
            .child(last_checked(read_at, cx))
            .child(refresh_button(
                "refresh-processes",
                t("Refresh process diagnostics"),
                state.processes.pending,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.fetch_diagnostics(Which::Processes, cx));
                },
                cx,
            ));
        kit::section(t("Live Processes"))
            .header_action(header)
            .child(grid)
            .children(errors(alerts, cx))
            .child(table)
            .into_any_element()
    }

    fn render_resource_history(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let state = &self.panes.diagnostics;
        let data = state.history.data.clone();
        let data = data.as_ref();
        let dots = |v: Option<String>| v.unwrap_or_else(|| "...".into());
        let grid = stats(
            vec![
                stat(
                    "cpu-time",
                    &t("CPU Time"),
                    dots(data.map(|d| cpu_time(num(d, "totalCpuSecondsApprox")))),
                    Some(t("Approximate active CPU time for the T3 server root process and its descendants during the selected window. It grows only while sampled processes use CPU and older samples leave as the window moves.")),
                    None,
                    cx,
                ),
                stat(
                    "samples",
                    &t("Samples"),
                    dots(data.map(|d| count(int(d, "retainedSampleCount")))),
                    Some(t("In-memory process samples retained by the server. The server samples only while diagnostics is open, and this resets when the server restarts.")),
                    None,
                    cx,
                ),
                stat(
                    "interval",
                    &t("Interval"),
                    dots(data.map(|d| match int(d, "sampleIntervalMs") {
                        0 => t("On demand"),
                        ms => duration(ms as f64),
                    })),
                    None,
                    None,
                    cx,
                ),
                stat(
                    "processes",
                    &t("Processes"),
                    dots(data.map(|d| count(list(Some(d), "topProcesses").len() as u64))),
                    None,
                    None,
                    cx,
                ),
            ],
            cx,
        );
        let mut alerts = Vec::new();
        if let Some(message) = some(data.and_then(|d| d.get("error"))).map(|e| text(e, "message"))
        {
            alerts.push((message.to_owned(), theme.danger));
        }
        if let Some(error) = &state.history.error {
            alerts.push((error.clone(), theme.danger));
        }
        let chart = history_chart(list(data, "buckets"), cx);
        let processes = list(data, "topProcesses");
        let shallowest = processes
            .iter()
            .filter(|p| p.get("isServerRoot") != Some(&json!(true)))
            .map(|p| int(p, "depth"))
            .min();
        let rows: Vec<Vec<AnyElement>> = processes
            .iter()
            .map(|process| {
                let root = process.get("isServerRoot") == Some(&json!(true));
                let depth = match (root, shallowest) {
                    (false, Some(min)) => (int(process, "depth") - min + 1).max(1),
                    _ => 0,
                }
                .min(6) as f32;
                let command = text(process, "command").to_owned();
                let key = text(process, "processKey").to_owned();
                let name = h_flex()
                    .min_w_0()
                    .gap_2()
                    .pl(px(depth * 10.))
                    .child(div().size(px(20.)).flex_none())
                    .child(div().size(px(6.)).flex_none().rounded_full().bg(if root {
                        crate::theme::extra(cx).warning.opacity(0.9)
                    } else {
                        success().opacity(0.8)
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!("hist-name-{key}")))
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .tooltip(code_tip(command.clone()))
                            .child(short_process_name(&command)),
                    )
                    .into_any_element();
                vec![
                    name,
                    mono(cpu_time(num(process, "cpuSecondsApprox")), None, cx),
                    mono(format!("{:.1}%", num(process, "currentCpuPercent")), None, cx),
                    mono(format!("{:.1}%", num(process, "avgCpuPercent")), None, cx),
                    mono(format!("{:.1}%", num(process, "maxCpuPercent")), None, cx),
                    mono(bytes(num(process, "maxRssBytes")), None, cx),
                    div()
                        .id(SharedString::from(format!("hist-cmd-{key}")))
                        .w_full()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .tooltip(code_tip(command.clone()))
                        .child(command)
                        .into_any_element(),
                    mono(
                        int(process, "pid").to_string(),
                        Some(theme.muted_foreground),
                        cx,
                    ),
                ]
            })
            .collect();
        let empty = rows.is_empty().then(|| {
            div()
                .px_5()
                .py_4()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(if state.history.initial() || data.is_none() {
                    t("Collecting process resource samples...")
                } else {
                    t("No process resource samples found for this window.")
                })
                .into_any_element()
        });
        let table = table(
            "resource-history",
            980.,
            11.,
            0.7,
            8.,
            false,
            &[
                col(0.24, false, 20., 16.),
                col(0.10, true, 12., 12.),
                col(0.10, true, 12., 12.),
                col(0.10, true, 12., 12.),
                col(0.10, true, 12., 12.),
                col(0.10, true, 12., 12.),
                col(0.16, false, 12., 12.),
                col(0.10, true, 12., 20.),
            ],
            &[t_jsx("Process"), t_jsx("CPU Time"), t_jsx("Current"), t_jsx("Average"), t_jsx("Peak"), t_jsx("Max Mem"), t_jsx("Command"), t_jsx("PID")],
            rows,
            empty,
            8.,
            Some(table_max_height(0.64, 704., self.panes.diagnostics.viewport)),
            0.2,
            cx,
        );
        let read_at = data.and_then(|d| d.get("readAt")).and_then(Value::as_str);
        let (window_view, refresh_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let labels: Vec<&'static str> = HISTORY_WINDOWS.iter().map(|w| w.0).collect();
        let header = h_flex()
            .gap(px(6.))
            .child(segmented(
                "process-history-period",
                &labels,
                state.history_window,
                move |index, _, cx| {
                    let _ = window_view.update(cx, |this, cx| this.pick_history_window(index, cx));
                },
                cx,
            ))
            .child(last_checked(read_at, cx))
            .child(refresh_button(
                "refresh-history",
                t("Refresh resource history"),
                state.history.pending,
                move |_, cx| {
                    let _ =
                        refresh_view.update(cx, |this, cx| this.fetch_diagnostics(Which::History, cx));
                },
                cx,
            ));
        kit::section(t("Resource History"))
            .header_action(header)
            .child(grid)
            .children(errors(alerts, cx))
            .child(chart)
            .child(table)
            .into_any_element()
    }

    fn render_trace_sections(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let state = &self.panes.diagnostics;
        let data = state.trace.data.clone();
        let data = data.as_ref();
        let initial = state.trace.initial() || data.is_none() && state.trace.error.is_none();
        let dots = |v: Option<String>| v.unwrap_or_else(|| "...".into());
        let failures = data.map(|d| int(d, "failureCount"));
        let slow = data.map(|d| int(d, "slowSpanCount"));
        let parse_errors = data.map(|d| int(d, "parseErrorCount"));
        let grid = stats(
            vec![
                stat(
                    "spans",
                    &t("Spans"),
                    dots(data.map(|d| count(int(d, "recordCount")))),
                    None,
                    None,
                    cx,
                ),
                stat(
                    "failures",
                    &t("Failures"),
                    dots(failures.map(count)),
                    None,
                    failures.filter(|n| *n > 0).map(|_| theme.danger),
                    cx,
                ),
                stat(
                    "slow-spans",
                    &t("Slow Spans"),
                    dots(slow.map(count)),
                    Some(match data {
                        Some(d) => t_with(
                            "Spans with a duration of {duration} or longer.",
                            &[("duration", &duration(num(d, "slowSpanThresholdMs")))],
                        ),
                        None => t("Spans at or above the configured slow-span threshold."),
                    }),
                    slow.filter(|n| *n > 0).map(|_| extra.warning_foreground),
                    cx,
                ),
                stat(
                    "parse-errors",
                    &t("Parse Errors"),
                    dots(parse_errors.map(count)),
                    None,
                    parse_errors
                        .filter(|n| *n > 0)
                        .map(|_| extra.warning_foreground),
                    cx,
                ),
            ],
            cx,
        );
        let mut alerts = Vec::new();
        if let Some(error) = &state.logs_error {
            alerts.push((error.clone(), theme.danger));
        }
        if let Some(error) = some(data.and_then(|d| d.get("error"))) {
            let partial = some(data.and_then(|d| d.get("partialFailure"))) == Some(&json!(true));
            let message = text(error, "message");
            alerts.push(if partial {
                (
                    t_with(
                        "Some trace files could not be read, so diagnostics may be incomplete. {message}",
                        &[("message", message)],
                    ),
                    extra.warning_foreground,
                )
            } else {
                (message.to_owned(), theme.danger)
            });
        }
        if let Some(error) = &state.trace.error {
            alerts.push((error.clone(), theme.danger));
        }
        let logs_path = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/observability/logsDirectoryPath")
            .and_then(Value::as_str)
            .is_some();
        let can_open = self.can_scope("orchestration:operate") && logs_path && !state.opening_logs;
        let read_at = data.and_then(|d| d.get("readAt")).and_then(Value::as_str);
        let (open_view, refresh_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let folder = kit::ghost_icon_button("open-logs-folder", Lucide::FolderOpen, 24., 14., cx)
            .tooltip(tip(t_jsx("Open logs folder")))
            .map(|d| {
                if can_open {
                    d.on_click(move |_, _, cx| {
                        let _ = open_view.update(cx, |this, cx| this.open_logs_folder(cx));
                    })
                } else {
                    d.opacity(0.64)
                }
            });
        let header = h_flex()
            .gap(px(6.))
            .child(last_checked(read_at, cx))
            .child(folder)
            .child(refresh_button(
                "refresh-trace",
                t("Refresh trace diagnostics"),
                state.trace.pending,
                move |_, cx| {
                    let _ =
                        refresh_view.update(cx, |this, cx| this.fetch_diagnostics(Which::Trace, cx));
                },
                cx,
            ));
        let mut sections = vec![
            kit::section(t("Trace Diagnostics"))
                .header_action(header)
                .child(grid)
                .children(errors(alerts, cx))
                .into_any_element(),
        ];

        let muted = theme.muted_foreground;
        let span_name = |name: &str| {
            div()
                .min_w_0()
                .whitespace_normal()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(name.to_owned())
                .into_any_element()
        };
        let when = |iso: &str, cx: &App| mono(relative_label(iso), Some(muted), cx);
        let section = |title: String, body: AnyElement| {
            kit::section(title).child(body).into_any_element()
        };

        // Latest Failures.
        let latest = list(data, "latestFailures").to_vec();
        let body = if latest.is_empty() {
            empty_rows(
                if initial {
                    t("Loading failures...")
                } else {
                    t("No failed spans found.")
                },
                cx,
            )
        } else {
            let rows = latest
                .iter()
                .map(|failure| {
                    let key = format!("latest:{}:{}", text(failure, "traceId"), text(failure, "spanId"));
                    vec![
                        span_name(text(failure, "name")),
                        div()
                            .text_color(muted)
                            .child(expandable(key.clone(), text(failure, "cause"), 3, t("Show full error"), state.expanded.contains(&key), cx))
                            .into_any_element(),
                        mono(duration(num(failure, "durationMs")), None, cx),
                        when(text(failure, "endedAt"), cx),
                    ]
                })
                .collect();
            let (columns, width) = auto_columns(
                window,
                state.card_width,
                640.,
                &[
                    AutoCol {
                        header: t("Span"),
                        cells: latest.iter().map(|f| text(f, "name").to_owned()).collect(),
                        face: Face::Medium,
                        nowrap: false,
                        pl: 20.,
                        pr: 16.,
                    },
                    AutoCol {
                        header: t("Cause"),
                        cells: latest.iter().map(|f| text(f, "cause").to_owned()).collect(),
                        face: Face::Sans,
                        nowrap: false,
                        pl: 16.,
                        pr: 16.,
                    },
                    AutoCol {
                        header: t("Duration"),
                        cells: latest.iter().map(|f| duration(num(f, "durationMs"))).collect(),
                        face: Face::Mono,
                        nowrap: false,
                        pl: 16.,
                        pr: 16.,
                    },
                    AutoCol {
                        header: t("Ended"),
                        cells: latest.iter().map(|f| relative_label(text(f, "endedAt"))).collect(),
                        face: Face::Mono,
                        nowrap: true,
                        pl: 16.,
                        pr: 20.,
                    },
                ],
                cx,
            );
            table(
                "latest-failures",
                width,
                11.,
                0.7,
                10.,
                true,
                &columns,
                &[t("Span"), t("Cause"), t("Duration"), t("Ended")],
                rows,
                None,
                12.,
                None,
                0.,
                cx,
            )
        };
        sections.push(section(t("Latest Failures"), body));

        // Most Common Failures.
        let common = list(data, "commonFailures").to_vec();
        let body = if common.is_empty() {
            empty_rows(
                if initial {
                    t("Loading failure groups...")
                } else {
                    t("No repeated failures found.")
                },
                cx,
            )
        } else {
            let rows = common
                .iter()
                .map(|failure| {
                    let key = format!("common:{}:{}", text(failure, "name"), text(failure, "cause"));
                    vec![
                        span_name(text(failure, "name")),
                        mono(count(int(failure, "count")), None, cx),
                        div()
                            .text_color(muted)
                            .child(expandable(key.clone(), text(failure, "cause"), 3, t("Show full error"), state.expanded.contains(&key), cx))
                            .into_any_element(),
                        when(text(failure, "lastSeenAt"), cx),
                    ]
                })
                .collect();
            let (columns, width) = auto_columns(
                window,
                state.card_width,
                760.,
                &[
                    AutoCol {
                        header: t("Span"),
                        cells: common.iter().map(|f| text(f, "name").to_owned()).collect(),
                        face: Face::Medium,
                        nowrap: false,
                        pl: 20.,
                        pr: 16.,
                    },
                    AutoCol {
                        header: t("Count"),
                        cells: common.iter().map(|f| count(int(f, "count"))).collect(),
                        face: Face::Mono,
                        nowrap: false,
                        pl: 16.,
                        pr: 16.,
                    },
                    AutoCol {
                        header: t("Cause"),
                        cells: common.iter().map(|f| text(f, "cause").to_owned()).collect(),
                        face: Face::Sans,
                        nowrap: false,
                        pl: 16.,
                        pr: 16.,
                    },
                    AutoCol {
                        header: t("Last Seen"),
                        cells: common.iter().map(|f| relative_label(text(f, "lastSeenAt"))).collect(),
                        face: Face::Mono,
                        nowrap: true,
                        pl: 16.,
                        pr: 20.,
                    },
                ],
                cx,
            );
            table(
                "common-failures",
                width,
                11.,
                0.7,
                10.,
                true,
                &columns,
                &[t("Span"), t("Count"), t("Cause"), t("Last Seen")],
                rows,
                None,
                12.,
                None,
                0.,
                cx,
            )
        };
        sections.push(section(t("Most Common Failures"), body));

        // Slowest Spans.
        let slowest = list(data, "slowestSpans").to_vec();
        let body = if slowest.is_empty() {
            empty_rows(
                if initial {
                    t("Loading slow spans...")
                } else {
                    t("No spans found.")
                },
                cx,
            )
        } else {
            let rows = slowest
                .iter()
                .map(|span| {
                    let key = format!("slow:{}:{}", text(span, "traceId"), text(span, "spanId"));
                    vec![
                        span_name(text(span, "name")),
                        mono(duration(num(span, "durationMs")), None, cx),
                        when(text(span, "endedAt"), cx),
                        div()
                            .w_full()
                            .text_color(muted)
                            .child(self.trace_cell(&key, text(span, "traceId"), cx))
                            .into_any_element(),
                    ]
                })
                .collect();
            table(
                "slowest-spans",
                900.,
                11.,
                0.7,
                10.,
                true,
                &[
                    col(0.44, false, 20., 16.),
                    col(0.14, false, 16., 16.),
                    col(0.12, false, 16., 16.),
                    col(0.30, false, 16., 20.),
                ],
                &[t("Span"), t("Duration"), t("Ended"), t("Trace")],
                rows,
                None,
                12.,
                None,
                0.,
                cx,
            )
        };
        sections.push(section(t("Slowest Spans"), body));

        // Span Logs.
        let logs = list(data, "latestWarningAndErrorLogs").to_vec();
        let body = if logs.is_empty() {
            empty_rows(
                if initial {
                    t("Loading recent logs...")
                } else {
                    t("No warnings or errors found.")
                },
                cx,
            )
        } else {
            let mono_family = theme.mono_font_family.clone();
            let level_bg = muted_fill(1., cx);
            let rows = logs
                .iter()
                .enumerate()
                .map(|(index, event)| {
                    let key = format!("log:{index}:{}:{}", text(event, "traceId"), text(event, "seenAt"));
                    vec![
                        when(text(event, "seenAt"), cx),
                        div()
                            .flex()
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(level_bg)
                                    .font_family(mono_family.clone())
                                    .tw_2xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground.opacity(0.8))
                                    .child(text(event, "level").to_uppercase()),
                            )
                            .into_any_element(),
                        div()
                            .w_full()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(text(event, "spanName").to_owned())
                            .into_any_element(),
                        div()
                            .text_color(muted)
                            .child(expandable(
                                key.clone(),
                                text(event, "message"),
                                2,
                                t("Show full message"),
                                state.expanded.contains(&key),
                                cx,
                            ))
                            .into_any_element(),
                        div()
                            .w_full()
                            .text_color(muted)
                            .child(self.trace_cell(&key, text(event, "traceId"), cx))
                            .into_any_element(),
                    ]
                })
                .collect();
            table(
                "span-logs",
                920.,
                11.,
                0.7,
                10.,
                true,
                &[
                    col(0.11, false, 20., 16.),
                    col(0.09, false, 16., 16.),
                    col(0.24, false, 16., 16.),
                    col(0.26, false, 16., 16.),
                    col(0.30, false, 16., 20.),
                ],
                &[t_jsx("Time"), t_jsx("Level"), t_jsx("Span"), t_jsx("Message"), t_jsx("Trace")],
                rows,
                None,
                12.,
                None,
                0.15,
                cx,
            )
        };
        sections.push(section(t("Span Logs"), body));

        // Top Span Names.
        let top = list(data, "topSpansByCount").to_vec();
        let body = if top.is_empty() {
            empty_rows(
                if initial {
                    t("Loading span names...")
                } else {
                    t("No spans found.")
                },
                cx,
            )
        } else {
            let rows = top
                .iter()
                .map(|span| {
                    vec![
                        span_name(text(span, "name")),
                        mono(count(int(span, "count")), None, cx),
                        mono(count(int(span, "failureCount")), None, cx),
                        mono(duration(num(span, "averageDurationMs")), None, cx),
                        mono(duration(num(span, "maxDurationMs")), None, cx),
                    ]
                })
                .collect();
            table(
                "top-spans",
                760.,
                11.,
                0.7,
                10.,
                true,
                &[
                    col(0.48, false, 20., 16.),
                    col(0.13, false, 16., 16.),
                    col(0.13, false, 16., 16.),
                    col(0.13, false, 16., 16.),
                    col(0.13, false, 16., 20.),
                ],
                &[t("Span"), t("Count"), t("Failures"), t("Average"), t("Max")],
                rows,
                None,
                12.,
                None,
                0.,
                cx,
            )
        };
        sections.push(section(t("Top Span Names"), body));
        sections
    }
}

/// `max-h-[min(64vh,44rem)]` against the window.
pub(super) fn table_max_height(vh: f32, rem_cap: f32, viewport: Pixels) -> Pixels {
    px((f32::from(viewport) * vh).min(rem_cap))
}

/// `visibleProcessTree`: rows in order, hiding the ones under a collapsed process.
fn visible_process_tree<'a>(processes: &'a [Value], collapsed: &HashSet<u64>) -> Vec<&'a Value> {
    let mut visible = Vec::new();
    let mut hidden_depth: Option<u64> = None;
    for process in processes {
        let depth = int(process, "depth");
        if let Some(limit) = hidden_depth {
            if depth > limit {
                continue;
            }
            hidden_depth = None;
        }
        visible.push(process);
        if collapsed.contains(&int(process, "pid")) {
            hidden_depth = Some(depth);
        }
    }
    visible
}

/// `ProcessResourceHistoryChart`: each bucket's peak CPU behind its average, scaled to the
/// window's highest peak. Plain quads, painted when the data changes.
fn history_chart(buckets: &[Value], cx: &App) -> AnyElement {
    let theme = cx.theme();
    let max = buckets
        .iter()
        .map(|b| num(b, "maxCpuPercent"))
        .fold(1., f64::max);
    // `h-28` less `p-2`.
    let inner = 96.;
    let height = |value: f64| px(inner * ((value / max) * 100.).max(2.) as f32 / 100.);
    let (peak, average) = (theme.foreground.opacity(0.15), theme.foreground.opacity(0.6));
    div()
        .px_5()
        .py_3()
        .child(
            h_flex()
                .h(px(112.))
                .items_end()
                .gap_1()
                .overflow_hidden()
                .rounded(px(2.))
                .bg(muted_fill(0.1, cx))
                .p_2()
                .children(buckets.iter().enumerate().map(|(index, bucket)| {
                    let (avg, top) = (num(bucket, "avgCpuPercent"), num(bucket, "maxCpuPercent"));
                    div()
                        .id(SharedString::from(format!("history-bucket-{index}")))
                        .h_full()
                        .min_w(px(4.))
                        .flex_1()
                        .relative()
                        .tooltip(tip(t_with(
                            "Avg {average}%, peak {peak}%",
                            &[("average", &format!("{avg:.1}")), ("peak", &format!("{top:.1}"))],
                        )))
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(height(top))
                                .rounded_t(px(2.))
                                .bg(peak),
                        )
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(height(avg))
                                .rounded_t(px(2.))
                                .bg(average),
                        )
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_right_aligned_header_overflows_past_its_end_like_a_block() {
        use super::right_lines;
        assert_eq!(right_lines(&[30., 20.], 4., 60.), vec![(0..2, true)]);
        assert_eq!(right_lines(&[30., 40.], 4., 60.), vec![(0..1, true), (1..2, true)]);
        assert_eq!(right_lines(&[90.], 4., 60.), vec![(0..1, false)]);
        assert_eq!(right_lines(&[20., 90., 10.], 4., 60.), vec![(0..1, true), (1..2, false), (2..3, true)]);
    }
    use super::{count, cpu_time, duration, process_name, short_process_name, visible_process_tree};
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn formats_like_the_web() {
        assert_eq!(count(1234567), "1,234,567");
        assert_eq!(count(12), "12");
        assert_eq!(duration(999.4), "999 ms");
        assert_eq!(duration(1500.), "1.50 s");
        assert_eq!(duration(12_340.), "12.3 s");
        assert_eq!(duration(2_000.), "2 s");
        assert_eq!(cpu_time(59.97), "1m");
        assert_eq!(cpu_time(5.), "5s");
        assert_eq!(cpu_time(12.34), "12.3s");
        assert_eq!(cpu_time(7_200.), "2h");
        assert_eq!(process_name("\"/usr/bin/node\" server.js"), "node");
        assert_eq!(process_name("C:\\tools\\git.exe status"), "git.exe");
        assert_eq!(short_process_name(&"a".repeat(50)), format!("{}...", "a".repeat(39)));
    }

    #[test]
    fn collapsing_hides_deeper_rows_until_the_next_sibling() {
        let rows = vec![
            json!({"pid": 1, "depth": 0}),
            json!({"pid": 2, "depth": 1}),
            json!({"pid": 3, "depth": 2}),
            json!({"pid": 4, "depth": 1}),
        ];
        let collapsed = HashSet::from([2]);
        let pids: Vec<u64> = visible_process_tree(&rows, &collapsed)
            .iter()
            .map(|p| p["pid"].as_u64().unwrap())
            .collect();
        assert_eq!(pids, vec![1, 2, 4]);
    }
}
