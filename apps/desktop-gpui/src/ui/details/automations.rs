//! Automations: `chat/ThreadAutomationsPanel.tsx`. The scheduled tasks bound to the thread
//! (`scheduledTasksLive`), each with its schedule, edit, run now and an on/off switch. The
//! whole panel scrolls, so density does not count it (`data-thread-automations-panel`).

use crate::i18n::{t, t_with};
use crate::i18n::t_jsx;
use super::blocks::{HEADING, SECTION_PADDING, Size, heading, section};
use super::fill;
use crate::model::str_field;
use crate::state::Stores;
use crate::theme::color::{Color, Oklch};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// The stream the block keeps while it shows.
pub const STREAM: &str = "details-automations";
/// A row's `py-1.5` around its title and schedule lines.
const TASK_ROW: f32 = 12. + 20. + 16.;
/// The list's `max-h-[13.5rem]`.
const LIST_MAX: f32 = 216.;

/// The thread's tasks, as the stream lists them.
pub fn for_thread<'a>(list: Option<&'a Value>, thread_id: &str) -> Vec<&'a Value> {
    list.and_then(|l| l.get("tasks"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|task| str_field(task, "threadId") == Some(thread_id))
        .collect()
}

pub fn size(count: usize) -> Size {
    if count == 0 {
        return Size::ZERO;
    }
    Size::list(SECTION_PADDING + HEADING + (TASK_ROW * count as f32).min(LIST_MAX))
}

fn time_of_day(hhmm: &str, hour12: bool) -> String {
    chrono::NaiveTime::parse_from_str(hhmm, "%H:%M")
        .map(|t| {
            if hour12 {
                t.format("%-I:%M %p").to_string()
            } else {
                t.format("%H:%M").to_string()
            }
        })
        .unwrap_or_else(|_| hhmm.to_owned())
}

/// `scheduleLabel`, in the viewer's zone.
pub fn schedule_label(schedule: &Value, hour12: bool) -> String {
    match str_field(schedule, "type") {
        Some("webhook") => t("On webhook"),
        Some("once") => {
            let at = str_field(schedule, "runAt")
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|at| {
                    let at = at.with_timezone(&chrono::Local);
                    if hour12 {
                        at.format("%b %-d, %-I:%M %p").to_string()
                    } else {
                        at.format("%b %-d, %H:%M").to_string()
                    }
                })
                .unwrap_or_default();
            t_with("Once, {time}", &[("time", &at)])
        }
        Some("interval") => {
            let ms = schedule.get("everyMs").and_then(Value::as_u64).unwrap_or(0);
            if ms.is_multiple_of(60_000) {
                t_with("Every {minutes} min", &[("minutes", &crate::i18n::number(ms / 60_000))])
            } else {
                t_with("Every {seconds} sec", &[("seconds", &crate::i18n::number((ms as f64 / 1000.).round()))])
            }
        }
        _ => {
            let time = time_of_day(str_field(schedule, "timeOfDay").unwrap_or("00:00"), hour12);
            let mut days: Vec<u64> = schedule
                .get("weekdays")
                .and_then(Value::as_array)
                .map(|d| {
                    d.iter()
                        .filter_map(Value::as_u64)
                        .filter(|d| *d <= 6)
                        .collect()
                })
                .unwrap_or_default();
            days.sort_unstable();
            days.dedup();
            const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            if days.is_empty() || days.len() == 7 {
                t_with("Daily at {time}", &[("time", &time)])
            } else if days == [1, 2, 3, 4, 5] {
                t_with("Weekdays at {time}", &[("time", &time)])
            } else {
                let names: Vec<&str> = days.iter().map(|d| NAMES[*d as usize]).collect();
                t_with("{days} at {time}", &[("days", &names.join(", ")), ("time", &time)])
            }
        }
    }
}

/// `relativeLabel`: "in 5m", "in under a minute", or how long ago.
fn relative(iso: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return t("Not scheduled");
    };
    let ms = (at.with_timezone(&chrono::Utc) - now).num_milliseconds();
    if ms <= 0 {
        return crate::ui::settings::kit::ago(iso);
    }
    let minutes = (ms + 59_999) / 60_000;
    if minutes < 2 {
        return t("in under a minute");
    }
    if minutes < 60 {
        return t_with("in {minutes}m", &[("minutes", &crate::i18n::number(minutes))]);
    }
    let hours = (minutes as f64 / 60.).round();
    if hours < 24. {
        t_with("in {hours}h", &[("hours", &crate::i18n::number(hours))])
    } else {
        t_with("in {days}d", &[("days", &crate::i18n::number((hours / 24.).round()))])
    }
}

/// `taskScheduleLine`.
pub fn schedule_line(task: &Value, hour12: bool, now: chrono::DateTime<chrono::Utc>) -> String {
    let schedule = task
        .get("schedule")
        .map_or_else(String::new, |s| schedule_label(s, hour12));
    let enabled = task
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(policy) = str_field(task, "blockedByPolicy") {
        format!("{schedule} · {policy}")
    } else if let (true, Some(next)) = (enabled, str_field(task, "nextRunAt")) {
        let next = crate::i18n::t_fill("next <ScheduledRelativeLabel/>", &[("ScheduledRelativeLabel", &relative(next, now))]);
        format!("{schedule} · {next}")
    } else if enabled {
        schedule
    } else {
        format!("{schedule} · {}", crate::i18n::t_jsx_ctx("paused", "automation state"))
    }
}

/// `THREAD_DETAILS_PANEL_ICON_ACTION_CLASS`: a 24px icon button.
fn icon_action(
    id: SharedString,
    glyph: Lucide,
    label: String,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let fill = fill(cx);
    div()
        .id(id)
        .size_6()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .text_color(cx.theme().popover_foreground)
        .tooltip(tip(label))
        .map(|d| {
            if enabled {
                d.cursor_pointer().hover(move |s| s.bg(fill))
            } else {
                d.opacity(0.64)
            }
        })
        .child(lucide(glyph).size(px(14.)))
}

/// `Switch` at its default size: a 30 by 18px track around a 14px thumb.
fn switch(checked: bool, enabled: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let thumb = if !checked && theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.background
    };
    div()
        .flex_none()
        .w(px(30.))
        .h(px(18.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(if checked { theme.primary } else { theme.input })
        .when(checked, |d| d.justify_end())
        .when(!enabled, |d| d.opacity(0.64))
        .child(div().size(px(14.)).rounded_full().bg(thumb).shadow_sm())
}

fn call(
    stores: &Stores,
    tag: &'static str,
    input: Value,
    failure: &'static str,
    done: impl Fn(&mut App) + 'static,
    cx: &mut App,
) {
    let reply = stores.client.call_with_reply(tag, input);
    let stores = stores.clone();
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| {
            done(cx);
            if let Ok(Err(error)) = result {
                stores.notify_error(format!("{}: {error}", t(failure)), cx);
            }
        })
    })
    .detach();
}

/// The block. `busy` is the task an action waits on; `set_busy` holds or clears it.
pub fn render(
    stores: &Stores,
    tasks: &[&Value],
    busy: Option<&str>,
    set_busy: impl Fn(&mut App, Option<String>) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let hour12 = crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "timestampFormat")
        .as_str()
        != Some("24-hour");
    let now = chrono::Utc::now();
    let manage = {
        let stores = stores.clone();
        icon_action(
            "details-automations-manage".into(),
            Lucide::Settings2,
            t_jsx("Manage scheduled tasks"),
            true,
            cx,
        )
        .on_click(move |_, _, cx| {
            crate::ui::settings::scheduled::open_task_link(&stores, String::new(), cx)
        })
    };
    let rows = tasks.iter().map(|task| {
        let id = str_field(task, "id").unwrap_or_default().to_owned();
        let title = str_field(task, "title")
            .unwrap_or("Untitled task")
            .to_owned();
        let enabled = task
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let running = str_field(task, "lastRunStatus") == Some("running");
        let line = schedule_line(task, hour12, now);
        let dot = match str_field(task, "lastRunStatus") {
            // `bg-sky-500`.
            Some("running") => Color::opaque(Oklch::new(0.685, 0.169, 237.323))
                .painted()
                .hsla(),
            Some("succeeded") => crate::ui::toast::success_color(),
            Some("failed") => theme.danger,
            _ => theme.muted_foreground.opacity(0.4),
        };
        let can_act = busy.is_none();
        let edit = {
            let stores = stores.clone();
            icon_action(
                format!("details-automation-edit-{id}").into(),
                Lucide::Pencil,
                t_jsx("Edit automation"),
                true,
                cx,
            )
            .on_click({
                let id = id.clone();
                move |_, _, cx| crate::ui::settings::scheduled::open_task_link(&stores, id.clone(), cx)
            })
        };
        let webhook = task.pointer("/schedule/type").and_then(Value::as_str) == Some("webhook");
        let run = (!webhook).then(|| {
            let runnable = can_act && !running;
            let action = icon_action(
                format!("details-automation-run-{id}").into(),
                Lucide::Play,
                t_jsx("Run now"),
                runnable,
                cx,
            );
            if !runnable {
                return action;
            }
            let (stores, id, set_busy) = (stores.clone(), id.clone(), set_busy.clone());
            action.on_click(move |_, _, cx| {
                set_busy(cx, Some(id.clone()));
                let done = set_busy.clone();
                call(
                    &stores,
                    "scheduledTasks.runNow",
                    json!({"id": id}),
                    "Could not run automation",
                    move |cx| done(cx, None),
                    cx,
                );
            })
        });
        let toggle = div()
            .id(SharedString::from(format!(
                "details-automation-switch-{id}"
            )))
            .flex_none()
            .child(switch(enabled, can_act, cx))
            .when(can_act, |d| {
                let (stores, id, set_busy) = (stores.clone(), id.clone(), set_busy.clone());
                d.cursor_pointer().on_click(move |_, _, cx| {
                    set_busy(cx, Some(id.clone()));
                    let done = set_busy.clone();
                    call(
                        &stores,
                        "scheduledTasks.setEnabled",
                        json!({"id": id, "enabled": !enabled}),
                        "Could not update automation",
                        move |cx| done(cx, None),
                        cx,
                    );
                })
            });
        let (tip_title, tip_line) = (title.clone(), line.clone());
        h_flex()
            .py(px(6.))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(8.))
            .child(
                div()
                    .relative()
                    .size_4()
                    .flex_none()
                    .child(super::icon(Lucide::CalendarClock, 16., cx))
                    .child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .right(px(-4.))
                            .size(px(6.))
                            .rounded_full()
                            .bg(dot),
                    ),
            )
            .child(
                v_flex()
                    .id(SharedString::from(format!("details-automation-{id}")))
                    .flex_1()
                    .min_w_0()
                    .tooltip(move |window, cx| {
                        let (title, line) = (tip_title.clone(), tip_line.clone());
                        Tooltip::element(move |_, cx| {
                            v_flex()
                                .child(div().font_weight(FontWeight::MEDIUM).child(title.clone()))
                                .child(
                                    div()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(line.clone()),
                                )
                        })
                        .build(window, cx)
                    })
                    .child(
                        div()
                            .truncate()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground.opacity(0.8))
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .tw_2xs()
                            .text_color(theme.muted_foreground)
                            .child(line),
                    ),
            )
            .child(edit)
            .children(run)
            .child(toggle)
            .into_any_element()
    });
    let list_height = (TASK_ROW * tasks.len() as f32).min(LIST_MAX);
    section(vec![
        heading(t("Automations"), Some(manage.into_any_element()), cx),
        div()
            .id("details-automations-list")
            .h(px(list_height))
            .overflow_y_scroll()
            .child(v_flex().children(rows))
            .into_any_element(),
    ])
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{for_thread, schedule_label, schedule_line, size};
    use serde_json::json;

    #[test]
    fn schedules_read_like_the_web() {
        assert_eq!(
            schedule_label(&json!({"type": "webhook"}), true),
            "On webhook"
        );
        assert_eq!(
            schedule_label(&json!({"type": "interval", "everyMs": 900_000}), true),
            "Every 15 min"
        );
        assert_eq!(
            schedule_label(&json!({"type": "interval", "everyMs": 1_500}), true),
            "Every 2 sec"
        );
        let weekdays =
            json!({"type": "fixed_time", "timeOfDay": "09:30", "weekdays": [5, 1, 2, 3, 4]});
        assert_eq!(schedule_label(&weekdays, true), "Weekdays at 9:30 AM");
        let some = json!({"type": "fixed_time", "timeOfDay": "17:00", "weekdays": [0, 6]});
        assert_eq!(schedule_label(&some, false), "Sun, Sat at 17:00");
    }

    #[test]
    fn the_line_says_when_it_runs_next_or_that_it_is_paused() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let task = json!({"enabled": true, "nextRunAt": "2026-01-01T00:30:00Z",
            "schedule": {"type": "interval", "everyMs": 1_800_000}});
        assert_eq!(
            schedule_line(&task, true, now),
            "Every 30 min · next in 30m"
        );
        let paused = json!({"enabled": false, "schedule": {"type": "webhook"}});
        assert_eq!(schedule_line(&paused, true, now), "On webhook · paused");
        let blocked = json!({"enabled": true, "blockedByPolicy": "Disabled by policy",
            "schedule": {"type": "webhook"}});
        assert_eq!(
            schedule_line(&blocked, true, now),
            "On webhook · Disabled by policy"
        );
    }

    #[test]
    fn only_the_thread_s_tasks_show_and_the_panel_scrolls() {
        let list = json!({"tasks": [{"id": "a", "threadId": "t1"}, {"id": "b", "threadId": "t2"}]});
        assert_eq!(for_thread(Some(&list), "t1").len(), 1);
        assert!(size(0).is_empty());
        assert_eq!(size(1).fitting, 0.);
        assert_eq!(size(1).lists, 18. + 36. + 48.);
        assert_eq!(size(9).lists, 18. + 36. + 216.);
    }
}
