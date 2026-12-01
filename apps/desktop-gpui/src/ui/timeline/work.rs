//! `TimelineWorkEntryRow.tsx`'s own rows: a failed provider turn (the usage limit as a warning,
//! other failures with their message), and what trails a created thread or an MCP notice.

use super::{Ctx, Size, Tone, button, inline_button, short_time, work_log_row};
use crate::model::thread::TurnItem;
use crate::model::timeline::now_ms;
use crate::theme;
use crate::ui::dialog::Variant;
use crate::ui::widgets::{Typography, lucide};
use crate::i18n::t_jsx;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;

/// The viewer's time zone by name, as `Intl.DateTimeFormat().resolvedOptions().timeZone` says.
fn zone_name() -> String {
    if let Ok(zone) = std::env::var("TZ")
        && !zone.trim().is_empty()
    {
        return zone.trim_start_matches(':').to_owned();
    }
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|path| {
            let path = path.to_string_lossy().into_owned();
            path.split_once("zoneinfo/").map(|(_, zone)| zone.to_owned())
        })
        .unwrap_or_else(|| chrono::Local::now().format("%Z").to_string())
}

/// `formatUpcomingTimestamp`: the time today, "tomorrow at", else the date before the time.
fn upcoming(ms: i64, now: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let (Some(at), Some(today)) = (
        Local.timestamp_millis_opt(ms).single(),
        Local.timestamp_millis_opt(now).single(),
    ) else {
        return String::new();
    };
    let days = (at.date_naive() - today.date_naive()).num_days();
    if days < 0 {
        return crate::model::timeline::day_aware_time(ms, now);
    }
    let time = at.format("%-I:%M %p").to_string();
    match days {
        0 => time,
        1 => crate::i18n::t_with("tomorrow at {time}", &[("time", &time)]),
        _ if at.year() == today.year() => format!("{} {time}", at.format("%-m/%-d")),
        _ => format!("{} {time}", at.format("%-m/%-d/%Y")),
    }
}

/// A failed `error` item: `Usage limit reached` in the warning color, else the failure in the
/// destructive color with its message under it.
pub fn provider_error(item: &TurnItem, label: &str, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let extra = theme::extra(cx);
    let failure = item.raw.get("failure").cloned().unwrap_or(Value::Null);
    let warning = failure.get("class").and_then(Value::as_str) == Some("usage_limit");
    let color = if warning { extra.warning } else { theme.danger };
    let label = if warning {
        match crate::model::timestamp_ms(failure.get("resetAt").and_then(Value::as_str)) {
            Some(reset) => crate::i18n::t_with(
                "Usage limit reached. Retry after {resetTime}.",
                &[("resetTime", &format!("{} ({})", upcoming(reset, now_ms()), zone_name()))],
            ),
            None => crate::i18n::t("Usage limit reached."),
        }
    } else {
        label.to_owned()
    };
    let message = failure.get("message").and_then(Value::as_str).unwrap_or("").to_owned();
    let verify = failure
        .get("verificationUrl")
        .and_then(Value::as_str)
        .map(str::to_owned);
    work_log_row(
        lucide(Lucide::CircleAlert).size(px(16.)).text_color(color),
        div()
            .tw_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .child(label),
        Some(
            div()
                .flex_none()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(short_time(item.started_ms()))
                .into_any_element(),
        ),
        true,
        cx,
    )
    .when(!warning && !message.is_empty(), |row| {
        row.child(
            div()
                .ml(px(28.))
                .py_1()
                .tw_sm()
                .line_height(relative(1.625))
                .whitespace_normal()
                .text_color(theme.foreground.opacity(0.8))
                .child(message),
        )
    })
    .when_some(verify, |row, url| {
        row.child(
            div().ml(px(28.)).pb_1().child(
                button(
                    SharedString::from(format!("verify-google-{}", item.id)),
                    None,
                    t_jsx("Verify Google account"),
                    Variant::Outline,
                    Size::Xs,
                    true,
                    cx,
                )
                .child(lucide(Lucide::ExternalLink).size(px(14.)).mx(px(-2.)).text_color(theme.muted_foreground))
                .on_click(move |_, _, cx| cx.open_url(&url)),
            ),
        )
    })
    .into_any_element()
}

/// "Open chat" after a created thread's row.
pub fn open_created(ctx: &Ctx, item: &TurnItem, cx: &App) -> Option<AnyElement> {
    let target = item.str("targetThreadId")?.to_owned();
    let (stores, current) = (ctx.stores.clone(), ctx.thread_id.clone());
    let primary = cx.theme().primary;
    Some(
        div()
            .id(SharedString::from(format!("open-created-{}", item.id)))
            .flex_none()
            .tw_sm()
            .text_color(primary)
            .cursor_pointer()
            .hover(|s| s.underline())
            .child(t_jsx("Open chat"))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                super::open_thread(&stores, &current, &target, false, cx)
            })
            .into_any_element(),
    )
}

/// "Open subagent" after a subagent's notification.
pub fn open_notified(ctx: &Ctx, item: &TurnItem, cx: &App) -> Option<AnyElement> {
    let source = item.raw.get("source")?;
    let kind = source.get("kind").and_then(Value::as_str)?;
    if !matches!(kind, "subagent" | "delegated_task") {
        return None;
    }
    let child = source.get("childThreadId").and_then(Value::as_str)?.to_owned();
    let (stores, current) = (ctx.stores.clone(), ctx.thread_id.clone());
    Some(
        inline_button(
            SharedString::from(format!("open-notified-{}", item.id)),
            t_jsx("Open subagent"),
            Tone::Default,
            true,
            cx,
        )
        .tw_sm()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            super::open_thread(&stores, &current, &child, false, cx)
        })
        .into_any_element(),
    )
}
