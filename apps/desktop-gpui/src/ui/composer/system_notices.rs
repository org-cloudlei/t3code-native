//! Notices about the machine and the provider's quota above the composer: the environment's
//! connection (`useSystemComposerBanners.tsx`) and a run stopped by a usage limit
//! (`UsageLimitRecoveryBanner.tsx`).

use super::ComposerView;
use super::notices::{Group, Notice, Variant, ghost_xs, glyph};
use crate::i18n::{t, t_with};
use crate::model::timestamp_ms;
use crate::environment::Phase;
use crate::state::Route;
use crate::i18n::t_jsx;
use crate::ui::widgets::{Typography, provider_logo};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// `ENVIRONMENT_RECONNECT_WARNING_GRACE_MS`: a reconnect this short says nothing.
const RECONNECT_GRACE_MS: i64 = 2_000;
/// `DISCONNECT_DELAY_MS`: how long an environment stays away before it can be disconnected.
const DISCONNECT_DELAY_MS: i64 = 20_000;
const CHATGPT_USAGE_LIMIT_CODE: &str = "subscription_sharing_usage_limit_exceeded";
const CHATGPT_WORKSPACE_USAGE_LIMIT_CODE: &str =
    "subscription_sharing_workplace_individual_usage_limit_exceeded";
const CHATGPT_USAGE_URL: &str = "https://chatgpt.com/#settings/Usage";
/// `CHATGPT_WORKSPACE_ADMIN_REQUEST`.
const CHATGPT_WORKSPACE_ADMIN_REQUEST: &str = "I've reached the limit for using my ChatGPT plan in T3 Code. Could you increase our workspace's usage limits so I can continue?\n\nGo to admin.openai.com → Workspace → Usage limits. Thank you!";

fn now_ms() -> i64 {
    crate::model::timeline::now_ms()
}

/// `formatUpcomingTimestamp` with the locale format: the time today, "tomorrow at" the time,
/// else the numeric date before the time; a past moment reads as `formatDayAwareTimestamp`.
pub(super) fn upcoming_time(ms: i64, now_ms: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let (Some(at), Some(now)) = (
        Local.timestamp_millis_opt(ms).single(),
        Local.timestamp_millis_opt(now_ms).single(),
    ) else {
        return String::new();
    };
    let days = (at.date_naive() - now.date_naive()).num_days();
    if days < 0 {
        return crate::model::timeline::day_aware_time(ms, now_ms);
    }
    let time = at.format("%-I:%M %p").to_string();
    match days {
        0 => time,
        1 => t_with("tomorrow at {time}", &[("time", &time)]),
        _ if at.year() == now.year() => format!("{} {time}", at.format("%-m/%-d")),
        _ => format!("{} {time}", at.format("%-m/%-d/%Y")),
    }
}

/// `limitRecoveryScheduleState` and what the banner shows from it.
#[derive(Debug, PartialEq)]
pub(super) struct Recovery {
    pub can_schedule: bool,
    pub scheduled: bool,
    pub snoozed: bool,
    pub reset_ms: Option<i64>,
    pub display_ms: Option<i64>,
    pub description: String,
}

pub(super) struct RecoveryInput<'a> {
    pub run_id: &'a str,
    pub reset_at: Option<&'a str>,
    pub stopped_at: Option<&'a str>,
    pub settled: bool,
    pub request_pending: bool,
    pub snoozed_until: Option<&'a str>,
    pub recovery: Option<&'a Value>,
}

pub(super) fn recovery(input: &RecoveryInput, now: i64) -> Recovery {
    let reset_ms = timestamp_ms(input.reset_at);
    let stopped_ms = timestamp_ms(input.stopped_at);
    let snoozed_ms = timestamp_ms(input.snoozed_until);
    // The server refuses recovery changes while a request is pending.
    let can_schedule = !input.settled
        && !input.request_pending
        && matches!((reset_ms, stopped_ms), (Some(r), Some(s)) if r > s);
    let recovery = input.recovery.filter(|r| {
        r.get("runId").and_then(Value::as_str) == Some(input.run_id)
            && r.get("resetAt").and_then(Value::as_str) == input.reset_at
    });
    let flag = |key: &str| {
        recovery
            .and_then(|r| r.get(key))
            .and_then(Value::as_bool)
            == Some(true)
    };
    let scheduled = flag("autoResume");
    let resumes = can_schedule && scheduled;
    let display_ms = match (resumes, reset_ms, snoozed_ms) {
        (true, Some(reset), Some(snoozed)) if snoozed > reset => Some(snoozed),
        _ => reset_ms,
    };
    let reset_passed = reset_ms.is_some_and(|r| r <= now);
    let display_passed = display_ms.is_some_and(|d| d <= now);
    // `limitRecoveryOwnsSnooze`; a snooze whose reset has passed is no longer active.
    let snoozed = flag("snooze") && snoozed_ms.is_some() && snoozed_ms == reset_ms && !reset_passed;
    let upcoming = resumes && !display_passed;
    let shown = if upcoming { display_ms } else { reset_ms };
    let description = match shown.map(|ms| upcoming_time(ms, now)) {
        Some(time) if upcoming => t_with("Resumes {time}", &[("time", &time)]),
        Some(time) if reset_passed => t_with("Reset {time}", &[("time", &time)]),
        Some(time) => t_with("Resets {time}", &[("time", &time)]),
        None => t("Reset time unavailable; retry manually"),
    };
    Recovery {
        can_schedule,
        scheduled,
        snoozed,
        reset_ms,
        display_ms,
        description,
    }
}

/// `InlineButton`: a text button in a notice's actions.
fn inline_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let foreground = theme.foreground;
    h_flex()
        .id(id.into())
        .flex_none()
        .h_6()
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(if enabled {
            theme.foreground.opacity(0.8)
        } else {
            theme.foreground.opacity(0.8 * 0.64)
        })
        .when(enabled, |b| {
            b.cursor_pointer()
                .hover(move |b| b.text_color(foreground))
        })
        .child(label.into())
}

impl ComposerView {
    /// The view's environment's connection changed: remember when it dropped, for the reconnect
    /// grace and the disconnect delay. Each environment, and each drop, starts its own.
    pub(super) fn track_connection(&mut self, cx: &mut Context<Self>) {
        let env = self.stores.view_env(cx);
        let phase = self.stores.environments.read(cx).phase(&env);
        let connected = phase == Phase::Connected
            // The primary reports nothing until its first attempt; that is not a lost connection.
            || (env.is_primary() && phase == Phase::Available);
        let tracked = self.offline_env.as_ref() == Some(&env);
        match (connected, self.offline_since) {
            (true, Some(_)) => {
                self.offline_since = None;
                self.offline_env = None;
            }
            (false, Some(_)) if tracked => {}
            (false, _) => {
                self.offline_since = Some(now_ms());
                self.offline_env = Some(env);
                self.wake_at(now_ms() + RECONNECT_GRACE_MS, cx);
                self.wake_at(now_ms() + DISCONNECT_DELAY_MS, cx);
            }
            _ => {}
        }
    }

    /// Repaints once at `at`, for copy that changes when a moment passes.
    pub(super) fn wake_at(&mut self, at: i64, cx: &mut Context<Self>) {
        let now = now_ms();
        if at <= now || self.wake.as_ref().is_some_and(|(pending, _)| *pending <= at && *pending > now) {
            return;
        }
        let delay = std::time::Duration::from_millis((at - now) as u64 + 50);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.wake = None;
                cx.notify();
            });
        });
        self.wake = Some((at, task));
    }

    /// `environment-unavailable`: the environment this thread or draft runs on is not connected
    /// (`useSystemComposerBanners`).
    pub(super) fn environment_notice(&mut self, cx: &mut Context<Self>) -> Option<Notice> {
        // The route may have moved to another machine since the last connection change.
        self.track_connection(cx);
        let since = self.offline_since?;
        let env = self.offline_env.clone()?;
        if env != self.stores.view_env(cx) {
            return None;
        }
        let view = self.stores.environment_view(&env, cx)?;
        if view.connected() {
            return None;
        }
        let reconnecting = matches!(view.phase, Phase::Connecting | Phase::Reconnecting);
        let awaiting = view.state.awaiting_approval();
        let now = now_ms();
        if reconnecting && !awaiting && now - since < RECONNECT_GRACE_MS {
            self.wake_at(since + RECONNECT_GRACE_MS, cx);
            return None;
        }
        let environment = [("environment", view.label.as_str())];
        let title = if awaiting {
            t_with("{environment} is waiting to approve this device", &environment)
        } else if reconnecting {
            t_with("{environment} is reconnecting", &environment)
        } else {
            t_with("{environment} is offline", &environment)
        };
        let mut notice = Notice::new(
            SharedString::from(format!("environment-unavailable:{env}")),
            glyph(Lucide::WifiOff, cx),
            title,
        )
        .variant(if view.phase == Phase::Error {
            Variant::Error
        } else {
            Variant::Warning
        })
        .group(Group::Environment);
        let description = if awaiting {
            view.state.error().map(str::to_owned)
        } else {
            view.diagnosis().map(|d| d.headline)
        };
        if let Some(description) = description {
            notice = notice.describe(description);
        }
        if view.phase != Phase::Connecting {
            let stores = self.stores.clone();
            let (retry_env, enabled) = (env.clone(), view.enabled);
            notice = notice.action(
                ghost_xs(
                    "environment-reconnect",
                    if reconnecting { t("Retry now") } else { t("Reconnect") },
                    cx,
                )
                .on_click(move |_, _, cx| {
                    // A retry does nothing while the environment is switched off.
                    if enabled {
                        stores.retry_environment(&retry_env);
                    } else {
                        stores.set_environment_enabled(&retry_env, true, cx);
                    }
                })
                .into_any_element(),
            );
        }
        // `canDisconnectActiveEnvironment`: a saved remote that stayed away for a while.
        if !env.is_primary() && now - since >= DISCONNECT_DELAY_MS {
            let stores = self.stores.clone();
            notice = notice.action(
                ghost_xs("environment-disconnect", t_jsx("Disconnect server"), cx)
                    .tooltip(crate::ui::widgets::tip(t(
                        "Hide this server's threads. Switch it on again in Environments.",
                    )))
                    .on_click(move |_, _, cx| {
                        stores.set_environment_enabled(&env, false, cx);
                        stores.replace(Route::Draft { project_id: None }, cx);
                    })
                    .into_any_element(),
            );
        } else if !env.is_primary() {
            self.wake_at(since + DISCONNECT_DELAY_MS, cx);
        }
        Some(notice)
    }

    /// `usageLimitRecoveryBannerItem`: the latest run stopped on a usage limit.
    pub(super) fn usage_limit_recovery_notice(&mut self, cx: &mut Context<Self>) -> Option<Notice> {
        let Route::Thread(thread_id) = self.route(cx) else {
            return None;
        };
        let shell = &self.stores.shell.read(cx).shell;
        let thread = shell.thread(&thread_id)?;
        let status = thread.activity_run_status.as_deref().unwrap_or(&thread.status);
        if status != "failed" || thread.last_error_class.as_deref() != Some("usage_limit") {
            return None;
        }
        let run_id = thread.latest_run_id.clone()?;
        let reset_at = thread.usage_limit_reset_at.clone();
        let recovery_value = thread.limit_recovery.clone();
        let error_code = thread.last_error_code.clone();
        let stopped_at = thread
            .latest_run_completed_at
            .clone()
            .or_else(|| thread.updated_at.clone());
        let settled = thread.settled_override.as_deref() == Some("settled");
        let snoozed_until = thread.snoozed_until.clone();
        let request_pending = self
            .thread
            .read(cx)
            .detail
            .requests
            .iter()
            .any(|r| r.status == "pending");
        let now = now_ms();
        let state = recovery(
            &RecoveryInput {
                run_id: &run_id,
                reset_at: reset_at.as_deref(),
                stopped_at: stopped_at.as_deref(),
                settled,
                request_pending,
                snoozed_until: snoozed_until.as_deref(),
                recovery: recovery_value.as_ref(),
            },
            now,
        );
        for deadline in [state.reset_ms, state.display_ms].into_iter().flatten() {
            if deadline > now {
                self.wake_at(deadline, cx);
            }
        }
        let workspace = error_code.as_deref() == Some(CHATGPT_WORKSPACE_USAGE_LIMIT_CODE);
        let chatgpt = workspace || error_code.as_deref() == Some(CHATGPT_USAGE_LIMIT_CODE);
        let mut notice = Notice::new(
            SharedString::from(format!("usage-limit-recovery:{run_id}")),
            if chatgpt {
                provider_logo("codex", 12., cx)
            } else {
                glyph(Lucide::Gauge, cx)
            },
            if chatgpt { t("ChatGPT usage limit reached") } else { t("Usage limit reached") },
        )
        .variant(Variant::Warning)
        .group(Group::Environment)
        .describe(if workspace {
            t("You've reached your workspace's limit for using your ChatGPT plan in other apps.")
        } else {
            state.description.clone()
        });
        if state.can_schedule && let Some(reset_at) = reset_at.clone() {
            let reset_passed = state.reset_ms.is_some_and(|r| r <= now);
            let saving = self.recovery_saving;
            let resume_label = if saving {
                t("Saving...")
            } else if state.scheduled {
                t("Cancel auto-resume")
            } else if reset_passed {
                t("Resume now")
            } else {
                t("Resume at reset")
            };
            let snooze_label = if saving {
                t("Saving...")
            } else if state.snoozed {
                t("Wake now")
            } else {
                t("Snooze until reset")
            };
            let snooze_enabled = !saving && (state.snoozed || !reset_passed);
            let update = |field: &'static str, value: bool| {
                let thread_id = thread_id.clone();
                let run_id = run_id.clone();
                let reset_at = reset_at.clone();
                cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                    if this.recovery_saving {
                        return;
                    }
                    let mut recovery = json!({"runId": run_id, "resetAt": reset_at});
                    recovery[field] = json!(value);
                    this.recovery_saving = true;
                    let reply = this.stores.client.call_with_reply(
                        "orchestration.dispatchCommand",
                        json!({
                            "type": "thread.metadata.update",
                            "commandId": crate::client::new_id(),
                            "threadId": thread_id,
                            "limitRecovery": recovery,
                        }),
                    );
                    cx.spawn(async move |this, cx| {
                        let result = reply.recv().await;
                        let _ = this.update(cx, |this, cx| {
                            this.recovery_saving = false;
                            if !matches!(result, Ok(Ok(_))) {
                                let message = match result {
                                    Ok(Err(error)) => error,
                                    _ => t("An error occurred."),
                                };
                                this.stores.toast(
                                    crate::state::ToastKind::Error,
                                    if field == "autoResume" {
                                        t("Could not change auto-resume")
                                    } else {
                                        t("Could not snooze thread")
                                    },
                                    Some(message.into()),
                                    Some(5),
                                    cx,
                                );
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                })
            };
            let resume = update("autoResume", !state.scheduled);
            let snooze = update("snooze", !state.snoozed);
            notice = notice.action(
                h_flex()
                    .gap_3()
                    .px_1()
                    .child(
                        inline_button("recovery-resume", resume_label, !saving, cx)
                            .on_click(resume),
                    )
                    .child(
                        inline_button("recovery-snooze", snooze_label, snooze_enabled, cx)
                            .when(snooze_enabled, |b| b.on_click(snooze)),
                    )
                    .into_any_element(),
            );
        }
        if chatgpt {
            notice = notice.action(if workspace {
                ghost_xs("recovery-admin-request", t_jsx("Copy request for admin"), cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            CHATGPT_WORKSPACE_ADMIN_REQUEST.to_owned(),
                        ));
                        this.stores.toast(
                            crate::state::ToastKind::Success,
                            t("Request copied"),
                            Some(t("Send it to your workspace admin.").into()),
                            Some(5),
                            cx,
                        );
                    }))
                    .into_any_element()
            } else {
                ghost_xs("recovery-manage-usage", t_jsx("Manage usage"), cx)
                    .on_click(|_, _, cx| cx.open_url(CHATGPT_USAGE_URL))
                    .into_any_element()
            });
        }
        Some(notice)
    }
}

#[cfg(test)]
mod tests {
    use super::{RecoveryInput, recovery};
    use serde_json::json;

    const RUN: &str = "run-1";

    fn input<'a>(recovery: Option<&'a serde_json::Value>, snoozed: Option<&'a str>) -> RecoveryInput<'a> {
        RecoveryInput {
            run_id: RUN,
            reset_at: Some("2026-12-01T10:00:00Z"),
            stopped_at: Some("2026-11-30T10:00:00Z"),
            settled: false,
            request_pending: false,
            snoozed_until: snoozed,
            recovery,
        }
    }

    #[test]
    fn schedules_only_a_future_reset_with_nothing_pending() {
        let before = crate::model::timestamp_ms(Some("2026-11-30T12:00:00Z")).unwrap();
        let state = recovery(&input(None, None), before);
        assert!(state.can_schedule && !state.scheduled && !state.snoozed);
        assert!(state.description.starts_with("Resets "));
        let mut pending = input(None, None);
        pending.request_pending = true;
        assert!(!recovery(&pending, before).can_schedule);
        let mut unknown = input(None, None);
        unknown.reset_at = None;
        let state = recovery(&unknown, before);
        assert!(!state.can_schedule);
        assert_eq!(state.description, "Reset time unavailable; retry manually");
    }

    #[test]
    fn an_auto_resume_reads_resumes_and_a_matching_snooze_wakes() {
        let before = crate::model::timestamp_ms(Some("2026-11-30T12:00:00Z")).unwrap();
        let scheduled = json!({"runId": RUN, "resetAt": "2026-12-01T10:00:00Z", "autoResume": true, "snooze": true});
        let state = recovery(&input(Some(&scheduled), Some("2026-12-01T10:00:00Z")), before);
        assert!(state.scheduled && state.snoozed);
        assert!(state.description.starts_with("Resumes "));
        // Another run's recovery does not count.
        let other = json!({"runId": "run-0", "resetAt": "2026-12-01T10:00:00Z", "autoResume": true});
        assert!(!recovery(&input(Some(&other), None), before).scheduled);
        let after = crate::model::timestamp_ms(Some("2026-12-02T12:00:00Z")).unwrap();
        let state = recovery(&input(None, None), after);
        assert!(state.description.starts_with("Reset "));
    }
}
