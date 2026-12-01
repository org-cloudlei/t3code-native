//! Maintenance (`MaintenanceSettingsPanel` in `SettingsPanels.tsx`, `BackgroundActivitySettings.tsx`,
//! `StorageCleanupSections` in `StorageSettings.tsx`): updates, background activity, retention of
//! artifacts and logs, the manual cleanup and its last run, and the way to diagnostics.

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::kit::{self, Choice, choice};
use super::panes::{self, Folded, PaneDialog, info_button, pretty, sm_button, sm_outline};
use super::{SettingsView, patch};
use crate::model::toast::Toast;
use crate::ui::dialog::{self, Variant};
use crate::ui::tracked::tracked;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

pub(super) const STREAM_KEY: &str = "settings:storage-cleanup";
pub(super) const STREAM_TAG: &str = "server.getStorageCleanupReport";

/// The two retention rules: their `storageCleanup` keys, titles and descriptions.
const RULES: [(&str, &str, &str); 2] = [
    (
        "browserArtifactsAfterDays",
        "Delete old browser artifacts",
        "Delete saved browser captures after this many days. Older capture links will no longer open.",
    ),
    (
        "logsAfterDays",
        "Delete old rotated logs",
        "Delete inactive rotated log files after this many days. Current logs are kept.",
    ),
];

#[derive(Default)]
pub(super) struct CleanupState {
    /// A rule switched on whose first age is not saved yet (`enabling`), by rule.
    pub drafts: [Option<u64>; 2],
    /// The draft was edited, so leaving the field saves it rather than dropping it.
    pub edited: [bool; 2],
    pub deleting: bool,
    pub last_run_open: bool,
}

/// `ResolvedBackgroundActivitySettings`, intervals in milliseconds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Activity {
    pub profile: &'static str,
    pub intervals: [u64; 4],
    pub pauses: [bool; 4],
}

/// `BACKGROUND_ACTIVITY_BOOLEAN_OVERRIDES` and the intervals' override keys.
const INTERVAL_KEYS: [&str; 4] = [
    "automaticGitFetchInterval",
    "providerHealthRefreshInterval",
    "hostPowerMonitorActiveInterval",
    "hostPowerMonitorIdleInterval",
];
const PAUSES: [(&str, &str); 4] = [
    ("pauseWhenHostLocked", "Pause when host is locked"),
    ("pauseWhenHostLowPower", "Pause on host low power"),
    ("pauseWhenClientLowPower", "Pause on client low power"),
    ("pauseWhenOnBattery", "Pause on battery"),
];
const PROFILES: [(&str, &str, &str); 3] = [
    (
        "balanced",
        "Balanced",
        "Pauses probes for idle clients, locked hosts, or low power mode.",
    ),
    (
        "performance",
        "Performance",
        "Allows scoped background probes while any subscribed client remains connected.",
    ),
    (
        "battery-saver",
        "Battery saver",
        "Also pauses background probes when the host or client is on battery.",
    ),
];

/// `PRESET_SETTINGS` in `packages/shared/src/backgroundActivitySettings.ts`.
fn preset(profile: &str) -> Activity {
    match profile {
        "performance" => Activity {
            profile: "performance",
            intervals: [15_000, 60_000, 30_000, 120_000],
            pauses: [true, false, false, false],
        },
        "battery-saver" => Activity {
            profile: "battery-saver",
            intervals: [0, 900_000, 60_000, 600_000],
            pauses: [true, true, true, true],
        },
        _ => Activity {
            profile: "balanced",
            intervals: [30_000, 300_000, 30_000, 300_000],
            pauses: [true, true, true, false],
        },
    }
}

fn profile_key(value: Option<&str>) -> &'static str {
    PROFILES
        .iter()
        .find(|(key, ..)| Some(*key) == value)
        .map_or("balanced", |(key, ..)| key)
}

/// `resolveServerBackgroundActivitySettings`, legacy `backgroundActivityProfile` included.
pub(super) fn resolve_activity(settings: &Value) -> Activity {
    let activity = settings
        .get("backgroundActivity")
        .cloned()
        .unwrap_or(Value::Null);
    let selection = activity
        .get("profile")
        .and_then(Value::as_str)
        .unwrap_or("balanced");
    let overrides = activity.get("overrides").cloned().unwrap_or(Value::Null);
    let untouched = selection == "balanced"
        && activity.get("baseProfile").is_none()
        && overrides.as_object().is_none_or(|o| o.is_empty());
    if untouched {
        let legacy = settings
            .get("backgroundActivityProfile")
            .and_then(Value::as_str);
        return preset(profile_key(legacy));
    }
    let base = if selection == "custom" {
        profile_key(activity.get("baseProfile").and_then(Value::as_str))
    } else {
        profile_key(Some(selection))
    };
    let mut resolved = preset(base);
    if selection == "custom" {
        for (slot, key) in resolved.intervals.iter_mut().zip(INTERVAL_KEYS) {
            if let Some(ms) = overrides.get(key).and_then(Value::as_f64) {
                *slot = ms.max(0.) as u64;
            }
        }
        for (slot, (key, _)) in resolved.pauses.iter_mut().zip(PAUSES) {
            if let Some(on) = overrides.get(key).and_then(Value::as_bool) {
                *slot = on;
            }
        }
    }
    resolved
}

/// `resolveBackgroundActivityProfileOption`: the preset these values equal, or `advanced`.
pub(super) fn activity_option(resolved: Activity) -> &'static str {
    [resolved.profile, "balanced", "performance", "battery-saver"]
        .into_iter()
        .find(|profile| {
            let p = preset(profile);
            p.intervals == resolved.intervals && p.pauses == resolved.pauses
        })
        .unwrap_or("advanced")
}

/// `backgroundActivityOverrideSettings`: every resolved value pinned, with `change` applied.
fn override_patch(settings: &Value, resolved: Activity, change: (&str, Value)) -> Value {
    let mut overrides = serde_json::Map::new();
    for (key, ms) in INTERVAL_KEYS.iter().zip(resolved.intervals) {
        overrides.insert((*key).into(), json!(ms));
    }
    for ((key, _), on) in PAUSES.iter().zip(resolved.pauses) {
        overrides.insert((*key).into(), json!(on));
    }
    overrides.insert(change.0.into(), change.1);
    let activity = settings.get("backgroundActivity");
    let selection = activity
        .and_then(|a| a.get("profile"))
        .and_then(Value::as_str)
        .unwrap_or("balanced");
    let base = if selection == "custom" {
        profile_key(
            activity
                .and_then(|a| a.get("baseProfile"))
                .and_then(Value::as_str),
        )
    } else {
        profile_key(Some(selection))
    };
    json!({"backgroundActivity": {
        "schemaVersion": 1,
        "profile": "custom",
        "baseProfile": base,
        "overrides": overrides,
    }})
}

/// `backgroundActivitySharedPolicySettings`: a new base, keeping custom overrides.
fn shared_policy_patch(settings: &Value, profile: &str) -> Value {
    let resolved = resolve_activity(settings);
    let custom = activity_option(resolved) == "advanced";
    let overrides = if custom {
        let base = preset(resolved.profile);
        let mut map = serde_json::Map::new();
        for (i, key) in INTERVAL_KEYS.iter().enumerate() {
            if resolved.intervals[i] != base.intervals[i] {
                map.insert((*key).into(), json!(resolved.intervals[i]));
            }
        }
        for (i, (key, _)) in PAUSES.iter().enumerate() {
            if resolved.pauses[i] != base.pauses[i] {
                map.insert((*key).into(), json!(resolved.pauses[i]));
            }
        }
        Value::Object(map)
    } else {
        json!({})
    };
    json!({"backgroundActivity": {
        "schemaVersion": 1, "profile": "custom", "baseProfile": profile, "overrides": overrides,
    }})
}

const DEFAULT_ACTIVITY: fn() -> Value =
    || json!({"schemaVersion": 1, "profile": "balanced", "overrides": {}});

/// The interval fields of the advanced dialog: min seconds and step (`IntervalSecondsField`).
const INTERVAL_FIELDS: [(&str, &str, u64, u64); 4] = [
    (
        "Git fetch interval",
        "Refresh remote branch status in the background.",
        0,
        5,
    ),
    (
        "Provider health interval",
        "Refresh provider availability, versions, and auth state. Model catalog updates follow Provider update checks.",
        0,
        30,
    ),
    (
        "Host power monitor",
        "Poll host power state while clients are active.",
        5,
        5,
    ),
    (
        "Idle host monitor",
        "Poll host power state when no foreground client is active.",
        5,
        30,
    ),
];

fn cleanup_value(settings: &Value, key: &str) -> Option<u64> {
    settings
        .pointer(&format!("/storageCleanup/{key}"))
        .and_then(Value::as_u64)
}

/// The `StorageCleanupSettings` and `WorktreeCleanupRules` that make Delete now do something.
fn has_rules(settings: &Value) -> bool {
    let enabled = |rules: Option<&Value>| {
        rules.is_some_and(|rules| {
            ["worktreeAfterDays", "worktreeSettledAfterDays"]
                .iter()
                .any(|key| rules.get(*key).is_some_and(|v| !v.is_null()))
                || ["worktreeOnMerge", "worktreeOnDelete", "worktreeUnchanged"]
                    .iter()
                    .any(|key| rules.get(*key) == Some(&json!(true)))
        })
    };
    let policy = settings.get("worktreeCleanup");
    let worktrees = match policy.and_then(|p| p.get("mode")).and_then(Value::as_str) {
        Some("custom") => enabled(policy.and_then(|p| p.get("rules"))),
        Some("off") => false,
        _ => enabled(settings.get("storageCleanup")),
    };
    let overrides = settings
        .get("projectSettingsOverrides")
        .and_then(Value::as_object)
        .is_some_and(|overrides| {
            overrides.values().any(|o| {
                o.pointer("/worktreeCleanup/mode") == Some(&json!("custom"))
                    && enabled(o.pointer("/worktreeCleanup/rules"))
            })
        });
    RULES
        .iter()
        .any(|(key, ..)| cleanup_value(settings, key).is_some())
        || worktrees
        || overrides
}

/// `formatBytes`: three significant figures, the unit picked after rounding.
pub(super) fn format_bytes(bytes: f64) -> String {
    fn scaled(value: f64) -> String {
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
    if bytes.round() < 1024. {
        return format!("{} B", bytes.round() as u64);
    }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut value = bytes / 1024.;
    let mut unit = 0;
    while scaled(value).parse::<f64>().unwrap_or(0.) >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    format!("{} {}", scaled(value), UNITS[unit])
}

/// `formatRelativeTimeLabel`.
fn relative(iso: &str) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let minutes = (chrono::Utc::now() - at.with_timezone(&chrono::Utc))
        .num_minutes()
        .max(0);
    let count = |n: i64| crate::i18n::number(n);
    match minutes {
        0 => t("just now"),
        1..60 => t_with("{count}m ago", &[("count", &count(minutes))]),
        60..1440 => t_with("{count}h ago", &[("count", &count(minutes / 60))]),
        _ => t_with("{count}d ago", &[("count", &count(minutes / 1440))]),
    }
}

/// `ui/number-field.tsx` at `size="sm"`: a 28px bordered group of −, the value, and +.
pub(super) fn number_field(
    id: &'static str,
    input: &Entity<InputState>,
    input_width: f32,
    suffix: Option<String>,
    on_step: impl Fn(i64, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let accent = theme.accent;
    let on_step = std::rc::Rc::new(on_step);
    let step = |delta: i64, icon: Lucide, left: bool| {
        let on_step = on_step.clone();
        div()
            .id(SharedString::from(format!(
                "{id}-{}",
                if left { "less" } else { "more" }
            )))
            .h_full()
            .px(px(9.))
            .flex()
            .items_center()
            .cursor_pointer()
            .map(|d| {
                if left {
                    d.rounded_l(px(7.))
                } else {
                    d.rounded_r(px(7.))
                }
            })
            .hover(move |s| s.bg(accent))
            .child(lucide(icon).size(px(16.)).text_color(theme.foreground))
            .on_click(move |_, window, cx| on_step(delta, window, cx))
    };
    let frame = h_flex()
        .h(px(28.))
        .flex_none()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow())
        .text_color(theme.foreground);
    crate::ui::widgets::input_focus_ring(frame, &input.read(cx).focus_handle(cx), cx)
        .child(step(-1, Lucide::Minus, true))
        .child(
            div().w(px(input_width)).child(
                Input::new(input)
                    .appearance(false)
                    .h(px(26.))
                    .px(px(9.))
                    .py_0()
                    .text_size(px(14.)),
            ),
        )
        .children(suffix.map(|suffix| div().pr_2().tw_xs().child(suffix)))
        .child(step(1, Lucide::Plus, false))
        .into_any_element()
}

fn set_text(input: &Entity<InputState>, text: String, window: &mut Window, cx: &mut App) {
    if input.read(cx).value().as_ref() != text {
        input.update(cx, |state, cx| state.set_value(text, window, cx));
    }
}

impl SettingsView {
    fn retention(&self, index: usize, cx: &App) -> Option<u64> {
        cleanup_value(self.settings(cx), RULES[index].0)
    }

    /// The age a rule's field shows: its unsaved first age, else the saved one.
    fn retention_shown(&self, index: usize, cx: &App) -> Option<u64> {
        self.panes.cleanup.drafts[index].or(self.retention(index, cx))
    }

    fn save_retention(&mut self, index: usize, days: Option<u64>) {
        patch(
            &self.stores,
            json!({"storageCleanup": { RULES[index].0: days }}),
        );
    }

    pub(super) fn edit_retention(&mut self, index: usize, cx: &mut Context<Self>) {
        let typed = self.panes.retention[index]
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if self.retention_shown(index, cx).map(|d| d.to_string()) != Some(typed) {
            self.panes.cleanup.edited[index] = true;
        }
    }

    /// Enter, or focus leaving the field: saves the age. Leaving an untouched first age drops
    /// it and the rule stays off (`RetentionControl`'s `enabling` draft).
    pub(super) fn commit_retention(
        &mut self,
        index: usize,
        text: &str,
        enter: bool,
        cx: &mut Context<Self>,
    ) {
        let draft = self.panes.cleanup.drafts[index];
        let saved = self.retention(index, cx);
        if draft.is_none() && saved.is_none() {
            return;
        }
        let parsed = text.replace(',', "").parse::<f64>().ok();
        let Some(next) = parsed else {
            self.panes.cleanup.edited[index] = false;
            cx.notify();
            return;
        };
        let days = (next.round() as i64).clamp(1, 3650) as u64;
        let untouched = !self.panes.cleanup.edited[index] && draft == Some(days);
        self.panes.cleanup.edited[index] = false;
        if untouched && !enter {
            self.panes.cleanup.drafts[index] = None;
            cx.notify();
            return;
        }
        self.panes.cleanup.drafts[index] = None;
        if saved != Some(days) {
            self.save_retention(index, Some(days));
        }
        cx.notify();
    }

    fn step_retention(&mut self, index: usize, delta: i64, cx: &mut Context<Self>) {
        let Some(current) = self.retention_shown(index, cx) else {
            return;
        };
        let next = (current as i64 + delta).clamp(1, 3650) as u64;
        if let Some(draft) = &mut self.panes.cleanup.drafts[index] {
            *draft = next;
            self.panes.cleanup.edited[index] = true;
        } else if Some(next) != self.retention(index, cx) {
            self.save_retention(index, Some(next));
        }
        cx.notify();
    }

    fn render_retention(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let (_, title, description) = RULES[index];
        let id: &'static str = if index == 0 {
            "storage-browser-artifacts"
        } else {
            "storage-logs"
        };
        let shown = self.retention_shown(index, cx);
        let input = self.panes.retention[index].clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        if let Some(days) = shown
            && !focused
        {
            set_text(&input, days.to_string(), window, cx);
        }
        let view = cx.entity().downgrade();
        let field = shown.map(|days| {
            number_field(
                id,
                &input,
                58.,
                Some(t_with("{count, plural, one {day} other {days}}", &[("count", &days.to_string())])),
                move |delta, _, cx| {
                    let _ = view.update(cx, |this, cx| this.step_retention(index, delta, cx));
                },
                cx,
            )
        });
        let toggle = cx.entity().downgrade();
        let focus = input.clone();
        kit::row(id, t(title))
            .desc(pretty(t(description)))
            .control(
                h_flex()
                    .gap_3()
                    .when(field.is_none(), |d| {
                        d.child(
                            div()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(tracked(t("Off"), 0.)),
                        )
                    })
                    .children(field)
                    .child(kit::switch(
                        id,
                        shown.is_some(),
                        true,
                        move |on, window, cx| {
                            let _ = toggle.update(cx, |this, cx| {
                                this.panes.cleanup.edited[index] = false;
                                if on {
                                    this.panes.cleanup.drafts[index] = Some(8);
                                    set_text(&focus, "8".into(), window, cx);
                                    focus.update(cx, |state, cx| state.focus(window, cx));
                                } else {
                                    let saved = this.retention(index, cx).is_some();
                                    this.panes.cleanup.drafts[index] = None;
                                    if saved {
                                        this.save_retention(index, None);
                                    }
                                }
                                cx.notify();
                            });
                        },
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn delete_now(&mut self, cx: &mut Context<Self>) {
        if self.panes.cleanup.deleting {
            return;
        }
        self.panes.cleanup.deleting = true;
        let label = self.environment_label(cx);
        let reply = self
            .stores
            .client
            .call_with_reply("server.runStorageCleanup", json!({}));
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.panes.cleanup.deleting = false;
                match result {
                    Ok(report) => {
                        let failure = report
                            .get("entries")
                            .and_then(Value::as_array)
                            .and_then(|entries| {
                                entries
                                    .iter()
                                    .find(|e| e.get("outcome") == Some(&json!("failed")))
                            })
                            .and_then(|e| e.get("reason").and_then(Value::as_str))
                            .map(str::to_owned);
                        if let Some(reason) = failure {
                            this.stores.show_toast(
                                Toast::error(t_with("Cleanup failed on {label}", &[("label", &label)]))
                                    .description(reason),
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        this.stores.show_toast(
                            Toast::error(t_with("Could not run cleanup on {label}", &[("label", &label)]))
                                .description(error),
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

    fn render_background_activity(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.settings(cx).clone();
        let resolved = resolve_activity(&settings);
        let option = activity_option(resolved);
        let label = |key: &str| {
            PROFILES
                .iter()
                .find(|(k, ..)| *k == key)
                .map_or_else(|| t_ctx("Advanced", "background activity power profile"), |(_, label, _)| t(label))
        };
        let description = if option == "advanced" {
            t_with(
                "Uses custom intervals. Shared policy: {profile}.",
                &[("profile", &label(resolved.profile))],
            )
        } else {
            PROFILES
                .iter()
                .find(|(k, ..)| *k == resolved.profile)
                .map_or_else(String::new, |(_, _, d)| t(d))
        };
        let current = settings
            .get("backgroundActivity")
            .cloned()
            .unwrap_or(Value::Null);
        let set = current != DEFAULT_ACTIVITY() && !current.is_null();
        let mut choices: Vec<Choice> = PROFILES
            .iter()
            .map(|(key, label, _)| choice(*key, t(label)))
            .collect();
        choices.push(choice("advanced", t_ctx("Advanced", "background activity power profile")));
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let view = cx.entity().downgrade();
        let configure = (option == "advanced").then(|| {
            let view = view.clone();
            kit::outline_icon_button(
                "background-activity-configure",
                Lucide::Settings,
                16.,
                None,
                cx,
            )
            .tooltip(tip(jsx("Configure background activity")))
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.open_background_dialog(window, cx));
            })
        });
        // Nearest-rounded, so the info button sits where the web puts it.
        kit::row("background-activity", tracked(t("Background activity"), 0.))
        .after_title(info_button(
            "background-policy-details",
            "This shared policy gates background work such as Git refreshes and provider health probes after their individual intervals elapse.",
            cx,
        ))
        .desc(pretty(description))
        .marker(self.default_marker(
            "background-activity",
            set,
            label(option),
            t("Balanced"),
            cx,
        ))
        .reset(set, move |_, _| {
            patch(&reset, json!({"backgroundActivity": DEFAULT_ACTIVITY()}))
        })
        .control(
            h_flex()
                .gap_2()
                .child(kit::select(
                    "background-activity-profile",
                    choices,
                    option,
                    move |value, window, cx| {
                        if value.as_ref() == "advanced" {
                            let _ = view.update(cx, |this, cx| this.open_background_dialog(window, cx));
                        } else {
                            patch(
                                &pick,
                                json!({"backgroundActivity": {"schemaVersion": 1, "profile": value.as_ref(), "overrides": {}}}),
                            );
                        }
                    },
                ))
                .children(configure),
        )
        .into_any_element()
    }

    fn open_background_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panes.dialog = Some(PaneDialog::BackgroundActivity);
        self.panes.dialog_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn commit_interval(&mut self, index: usize, text: &str, cx: &mut Context<Self>) {
        let (_, _, min, _) = INTERVAL_FIELDS[index];
        let settings = self.settings(cx).clone();
        let resolved = resolve_activity(&settings);
        let seconds = text
            .replace(',', "")
            .parse::<f64>()
            .map_or(min, |s| (s.round().max(0.) as u64).max(min));
        if seconds * 1000 != resolved.intervals[index] {
            patch(
                &self.stores,
                override_patch(
                    &settings,
                    resolved,
                    (INTERVAL_KEYS[index], json!(seconds * 1000)),
                ),
            );
        }
        cx.notify();
    }

    /// `BackgroundActivityAdvancedDialog`.
    pub(super) fn render_background_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let settings = self.settings(cx).clone();
        let resolved = resolve_activity(&settings);
        let border = theme.border;
        let pick = self.stores.clone();
        let picked = settings.clone();
        let policy = kit::select(
            "background-shared-policy",
            PROFILES.iter().map(|(k, l, _)| choice(*k, t(l))).collect(),
            resolved.profile,
            move |value, _, _| patch(&pick, shared_policy_patch(&picked, value.as_ref())),
        );
        let row = |title: String, description: String, control: AnyElement| {
            h_flex()
                .px_4()
                .py_3()
                .gap_3()
                .justify_between()
                .child(
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .tw_xs()
                                .line_height(px(19.5))
                                .text_color(theme.muted_foreground)
                                .child(description),
                        ),
                )
                .child(div().flex_none().child(control))
        };
        let mut rows: Vec<AnyElement> = vec![
            row(
                jsx("Shared policy"),
                jsx("Controls whether background work may run after a subscribed interval fires."),
                policy.into_any_element(),
            )
            .into_any_element(),
        ];
        for (index, (title, description, min, step)) in INTERVAL_FIELDS.iter().enumerate() {
            let input = self.panes.intervals[index].clone();
            if !input.read(cx).focus_handle(cx).is_focused(window) {
                set_text(
                    &input,
                    (resolved.intervals[index] / 1000).to_string(),
                    window,
                    cx,
                );
            }
            let view = cx.entity().downgrade();
            let (min, step) = (*min, *step);
            let ids = [
                "git-fetch-interval",
                "provider-health-interval",
                "host-power-active",
                "host-power-idle",
            ];
            let field = number_field(
                ids[index],
                &input,
                // `w-32` across the steppers and the value.
                58.,
                None,
                move |delta, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let settings = this.settings(cx).clone();
                        let resolved = resolve_activity(&settings);
                        let current = (resolved.intervals[index] / 1000) as i64;
                        let next = (current + delta * step as i64).max(min as i64) as u64;
                        patch(
                            &this.stores,
                            override_patch(
                                &settings,
                                resolved,
                                (INTERVAL_KEYS[index], json!(next * 1000)),
                            ),
                        );
                    });
                },
                cx,
            );
            rows.push(
                row(
                    if index == 0 { t(title) } else { jsx(title) },
                    jsx(description),
                    h_flex()
                        .gap_2()
                        .child(field)
                        .child(
                            div()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(jsx("seconds")),
                        )
                        .into_any_element(),
                )
                .into_any_element(),
            );
        }
        let switches = PAUSES.chunks(2).enumerate().map(|(pair_index, pair)| {
            h_flex().children(pair.iter().enumerate().map(|(i, (key, label))| {
                let index = pair_index * 2 + i;
                let on = resolved.pauses[index];
                let stores = self.stores.clone();
                let settings = settings.clone();
                let key: &'static str = key;
                h_flex()
                    .flex_1()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .justify_between()
                    .when(i == 0, |d| d.border_r_1().border_color(border))
                    .when(pair_index == 0, |d| d.border_b_1().border_color(border))
                    .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(t(label)))
                    .child(kit::switch(
                        SharedString::from(format!("pause-{key}")),
                        on,
                        true,
                        move |checked, _, _| {
                            patch(
                                &stores,
                                override_patch(&settings, resolved, (key, json!(checked))),
                            )
                        },
                        cx,
                    ))
            }))
        });
        let reset = self.stores.clone();
        dialog::popup("background-activity-popup", 576., cx)
            .child(
                v_flex()
                    .gap_2()
                    .px_6()
                    .pt_6()
                    .pb_3()
                    .child(
                        div()
                            .tw(20., 27.5)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(jsx("Background Activity")),
                    )
                    .child(div().tw_sm().text_color(theme.muted_foreground).child(
                        jsx("Tune the shared power policy and the background intervals that feed it."),
                    )),
            )
            .child(
                div()
                    .id("background-activity-panel")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pt_1()
                    .pb_6()
                    .child(
                        v_flex()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(border)
                            .bg(crate::theme::extra(cx).card)
                            .overflow_hidden()
                            .children(rows.into_iter().enumerate().map(|(index, row)| {
                                div()
                                    .when(index == 1, |d| d.border_t_1().border_color(border))
                                    .when(index >= 2, |d| d.border_t_1().border_color(border))
                                    .child(row)
                            }))
                            .child(
                                v_flex()
                                    .border_t_1()
                                    .border_color(border)
                                    .children(switches),
                            ),
                    ),
            )
            .child(
                dialog::footer(cx)
                    .child(
                        dialog::button(
                            "background-reset-all",
                            None,
                            t("Reset all"),
                            Variant::Outline,
                            cx,
                        )
                        .on_click(move |_, _, _| {
                            patch(&reset, json!({"backgroundActivity": DEFAULT_ACTIVITY()}))
                        }),
                    )
                    .child(
                        dialog::button("background-done", None, t("Done"), Variant::Primary, cx)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_pane_dialog(window, cx)
                            })),
                    ),
            )
            .child(
                dialog::close_button("background-close", cx).on_click(
                    cx.listener(|this, _, window, cx| this.close_pane_dialog(window, cx)),
                ),
            )
            .into_any_element()
    }

    pub(super) fn render_maintenance(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let settings = self.settings(cx).clone();
        let capabilities = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/environment/capabilities")
            .cloned()
            .unwrap_or(Value::Null);
        let connected =
            self.stores.shell.read(cx).connection == crate::state::Connection::Connected;
        let mut sections = vec![
            kit::section(t("Updates"))
                .child(self.server_flag(
                    "provider-update-checks",
                    "Provider update checks",
                    pretty(t("Check installed provider CLIs for newer available versions and fetch model catalog updates. When off, new models may not appear.")),
                    "enableProviderUpdateChecks",
                    true,
                    cx,
                ))
                .child(
                    self.server_flag(
                        "continue-threads-after-server-update",
                        "Continue threads after restarts",
                        pretty(t("Automatically resume interrupted threads after an update, crash, or machine restart on the selected environments.")),
                        "continueThreadsAfterServerUpdate",
                        true,
                        cx,
                    )
                    .when(!connected, |row| {
                        row.status(t("All selected connected environments must support restart continuation."))
                    }),
                )
                .into_any_element(),
            kit::section(t("Background activity"))
                .child(self.render_background_activity(cx))
                .child(self.server_flag(
                    "keep-awake-while-agents-work",
                    "Keep awake while agents work",
                    pretty(t("Stop the computer from going to sleep while agents are working, and let it sleep once they finish. Closing a laptop lid still puts it to sleep.")),
                    "keepAwakeWhileAgentsWork",
                    true,
                    cx,
                ))
                .into_any_element(),
        ];
        if capabilities.get("storageCleanup") == Some(&json!(true)) {
            sections.push(
                kit::section(t("Artifacts and logs"))
                    .child(self.render_retention(0, window, cx))
                    // Each rule sits in an `AnimatedHeight` that measures it without the divider
                    // above, so the web clips the second rule's last pixel.
                    .child(
                        div()
                            .mb(px(-1.))
                            .child(self.render_retention(1, window, cx)),
                    )
                    .into_any_element(),
            );
        } else {
            sections.push(
                kit::section(t("Artifacts and logs"))
                    .plain()
                    .child(
                        div()
                            .px_4()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(t("Update the selected environments to use storage cleanup, or choose a machine that supports it.")),
                    )
                    .into_any_element(),
            );
        }
        if capabilities.get("storageCleanupRun") == Some(&json!(true)) {
            sections.push(self.render_cleanup(&settings, cx));
        }
        sections.push(
            kit::section(t("Diagnostics"))
                .child(
                    kit::row("diagnostics", t("Diagnostics"))
                        .desc(pretty(t("Inspect processes, resource use, and logs on this environment.")))
                        .control(
                            sm_outline("view-diagnostics", jsx("View diagnostics"), true, cx).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.select(super::Pane::Diagnostics, window, cx)
                                }),
                            ),
                        ),
                )
                .into_any_element(),
        );
        sections
    }

    fn render_cleanup(&self, settings: &Value, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let rules = has_rules(settings);
        let stream = self
            .stream
            .filter(|(key, _)| *key == STREAM_KEY)
            .and_then(|(key, _)| self.stores.streams.read(cx).items.get(key).cloned());
        let report = stream.clone().filter(|r| r.is_object());
        let description = if !rules {
            t("Turn on a cleanup rule to use this.")
        } else if let Some(report) = &report {
            let failed = report
                .pointer("/counts/failed")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let when = relative(
                report
                    .get("finishedAt")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
            let bytes = format_bytes(
                report
                    .get("bytesFreed")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.),
            );
            match failed {
                0 => t_with("Last run {when}. {bytes} recovered.", &[("when", &when), ("bytes", &bytes)]),
                n => t_with(
                    "{count, plural, one {Last run {when}. {bytes} recovered. {count} item couldn't be removed.} other {Last run {when}. {bytes} recovered. {count} items couldn't be removed.}}",
                    &[("count", &crate::i18n::number(n)), ("when", &when), ("bytes", &bytes)],
                ),
            }
        } else if stream.is_some() {
            t("Cleanup hasn't run yet.")
        } else {
            t("Loading last run…")
        };
        let deleting = self.panes.cleanup.deleting;
        let enabled = rules && !deleting;
        let delete = sm_button(
            "storage-delete-now",
            t(if deleting {
                "Deleting…"
            } else {
                "Delete now"
            }),
            Variant::Outline,
            enabled,
            cx,
        )
        .when(enabled, |b| {
            b.on_click(cx.listener(|this, _, _, cx| this.delete_now(cx)))
        });
        let mut section = kit::section(t("Cleanup")).plain().child(kit::group(
            vec![
                kit::row("storage-delete-now", t("Delete now"))
                    .desc(pretty(description))
                    .control(delete)
                    .into_any_element(),
            ],
            cx,
        ));
        if let Some(report) = report {
            let counts = |key: &str| {
                report
                    .pointer(&format!("/counts/{key}"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            };
            let count = |key: &str| crate::i18n::number(counts(key));
            let summary = if counts("failed") > 0 {
                t_with(
                    "{removed} removed, {kept} kept, {failed} failed",
                    &[("removed", &count("removed")), ("kept", &count("kept")), ("failed", &count("failed"))],
                )
            } else {
                t_with("{removed} removed, {kept} kept", &[("removed", &count("removed")), ("kept", &count("kept"))])
            };
            let label = self.environment_label(cx);
            let entries = report
                .get("entries")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let omitted = report
                .get("omittedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let mut rows: Vec<AnyElement> = entries
                .iter()
                .enumerate()
                .map(|(index, entry)| cleanup_entry(index, entry, &label, cx))
                .collect();
            let note = |text: String| {
                div()
                    .px_4()
                    .py(px(10.))
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(text)
                    .into_any_element()
            };
            if omitted > 0 {
                rows.push(note(t_with(
                    "{omitted, plural, one {{environment}: {count} more result.} other {{environment}: {count} more results.}}",
                    &[("omitted", &omitted.to_string()), ("environment", &label), ("count", &crate::i18n::number_in(omitted, "en-US"))],
                )));
            }
            if entries.is_empty() && omitted == 0 {
                rows.push(note(crate::i18n::t_text("{1}: Nothing needed cleanup.", &[&label], None)));
            }
            let view = cx.entity().downgrade();
            section = section.child(panes::folded(
                Folded {
                    id: "storage-cleanup-last-run",
                    open: self.panes.cleanup.last_run_open,
                    title: "Last run",
                    summary: Some(summary),
                    control: None,
                    collapsed: None,
                    rows,
                },
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.panes.cleanup.last_run_open ^= true;
                        cx.notify();
                    });
                },
                cx,
            ));
        }
        section.into_any_element()
    }
}

/// `CleanupResults`: one removed, kept or failed item of a run.
fn cleanup_entry(index: usize, entry: &Value, machine: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let str_of = |key: &str| entry.get(key).and_then(Value::as_str);
    let kind = str_of("kind").unwrap_or("");
    let name = match kind {
        "worktree" => match str_of("threadId") {
            None => str_of("path").map_or_else(|| t("Worktrees"), str::to_owned),
            Some(_) => str_of("path")
                .and_then(|p| p.rsplit(['/', '\\']).find(|part| !part.is_empty()))
                .map_or_else(|| t("Worktrees"), str::to_owned),
        },
        "logs" => t("Rotated logs"),
        _ => t("Browser artifacts"),
    };
    let failed = str_of("outcome") == Some("failed");
    let mut facts: Vec<(String, String, bool)> = vec![(jsx("Machine"), machine.to_owned(), false)];
    if let Some(project) = str_of("projectPath") {
        facts.push((jsx("Project"), project.to_owned(), true));
    }
    if let Some(path) = str_of("path") {
        facts.push((jsx("Folder"), path.to_owned(), true));
    }
    if let Some(thread) = str_of("threadTitle") {
        facts.push((jsx("Thread"), thread.to_owned(), false));
    }
    let files = entry.get("files").and_then(Value::as_u64);
    let bytes = entry.get("bytes").and_then(Value::as_f64);
    let size = match str_of("outcome") {
        Some("removed") | Some("kept")
            if str_of("outcome") == Some("removed") || bytes.is_some() =>
        {
            let parts: Vec<String> = [
                (kind != "worktree").then_some(files).flatten().map(|n| {
                    t_with(
                        "{count, plural, one {{formatted} file} other {{formatted} files}}",
                        &[("count", &n.to_string()), ("formatted", &crate::i18n::number_in(n, "en-US"))],
                    )
                }),
                bytes.map(format_bytes),
            ]
            .into_iter()
            .flatten()
            .collect();
            Some(parts.join(" · "))
        }
        _ => None,
    };
    let mono = cx.theme().mono_font_family.clone();
    let muted = theme.muted_foreground;
    kit::row(SharedString::from(format!("cleanup-entry-{index}")), name)
        .desc(
            v_flex()
                .gap_2()
                .child(
                    div()
                        .when(failed, |d| d.text_color(theme.danger))
                        .child(str_of("reason").unwrap_or("").to_owned()),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .pl_3()
                        .border_l_1()
                        .border_color(theme.border.opacity(0.6))
                        .children(facts.into_iter().map(|(label, value, code)| {
                            h_flex()
                                .gap_3()
                                .items_start()
                                .child(div().flex_none().text_color(muted).child(label))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_color(theme.foreground.opacity(0.8))
                                        .when(code, |d| d.font_family(mono.clone()))
                                        .child(value),
                                )
                        })),
                ),
        )
        .when_some(size.filter(|s| !s.is_empty()), |row, size| {
            row.control(div().tw_xs().text_color(muted).child(size))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{activity_option, format_bytes, has_rules, resolve_activity};
    use serde_json::json;

    #[test]
    fn background_activity_matches_presets_until_customized() {
        let settings = json!({"backgroundActivity": {"schemaVersion": 1, "profile": "balanced", "overrides": {}}});
        assert_eq!(activity_option(resolve_activity(&settings)), "balanced");
        let custom = json!({"backgroundActivity": {"schemaVersion": 1, "profile": "custom", "baseProfile": "performance",
            "overrides": {"automaticGitFetchInterval": 15000}}});
        assert_eq!(activity_option(resolve_activity(&custom)), "performance");
        let advanced = json!({"backgroundActivity": {"schemaVersion": 1, "profile": "custom", "baseProfile": "balanced",
            "overrides": {"automaticGitFetchInterval": 45000}}});
        assert_eq!(activity_option(resolve_activity(&advanced)), "advanced");
    }

    #[test]
    fn cleanup_rules_and_sizes() {
        assert!(!has_rules(
            &json!({"storageCleanup": {"logsAfterDays": null, "worktreeOnMerge": false}})
        ));
        assert!(has_rules(&json!({"storageCleanup": {"logsAfterDays": 8}})));
        assert!(has_rules(
            &json!({"worktreeCleanup": {"mode": "custom", "rules": {"worktreeOnMerge": true}}})
        ));
        assert_eq!(format_bytes(0.), "0 B");
        assert_eq!(format_bytes(1536.), "1.50 KB");
    }
}
