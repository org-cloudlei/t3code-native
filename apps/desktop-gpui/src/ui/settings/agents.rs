//! The Agents pages: Threads, Browser, Devices and Scheduled tasks (`SettingsPanels.tsx`,
//! `IntegrationsSettings.tsx`, `DeviceSourcesSettings.tsx`, `ScheduledTasksSettings.tsx`).
//! Providers lives in `providers/`.

use super::kit::{self, Row, choice};
use super::{SettingsView, patch};
use crate::model::config::RUNTIME_MODES;
use crate::model::str_field;
use crate::theme;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, provider_logo, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// A provider's name and its (instance, slug, name) models, for the settings model menu.
type ModelGroup = (
    SharedString,
    Vec<(SharedString, SharedString, SharedString)>,
);

/// "in 5m", "in under a minute", "3h ago" (`scheduledTasksSettings.logic.ts`).
fn relative(iso: &str) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let seconds = (at.with_timezone(&chrono::Utc) - chrono::Utc::now()).num_seconds();
    if seconds <= 0 {
        return kit::ago(iso);
    }
    let minutes = (seconds + 59) / 60;
    if minutes < 2 {
        "in under a minute".into()
    } else if minutes < 60 {
        format!("in {minutes}m")
    } else if minutes < 24 * 60 {
        format!("in {}h", (minutes as f64 / 60.).round())
    } else {
        format!("in {}d", (minutes as f64 / 1440.).round())
    }
}

fn time_of_day(hhmm: &str) -> String {
    chrono::NaiveTime::parse_from_str(hhmm, "%H:%M")
        .map(|t| t.format("%-I:%M %p").to_string())
        .unwrap_or_else(|_| hhmm.to_owned())
}

/// `scheduleLabel`.
fn schedule_label(schedule: &Value) -> String {
    match str_field(schedule, "type") {
        Some("webhook") => "On webhook".into(),
        Some("once") => {
            let at = str_field(schedule, "runAt")
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|at| {
                    at.with_timezone(&chrono::Local)
                        .format("%b %-d, %-I:%M %p")
                        .to_string()
                })
                .unwrap_or_default();
            format!("Once, {at}")
        }
        Some("interval") => {
            let ms = schedule.get("everyMs").and_then(Value::as_u64).unwrap_or(0);
            if ms.is_multiple_of(60_000) {
                format!("Every {} min", ms / 60_000)
            } else {
                format!("Every {} sec", ms / 1000)
            }
        }
        Some("fixed_time") => {
            let time = time_of_day(str_field(schedule, "timeOfDay").unwrap_or("00:00"));
            let mut days: Vec<u64> = schedule
                .get("weekdays")
                .and_then(Value::as_array)
                .map(|d| d.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default();
            days.sort_unstable();
            days.dedup();
            const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            if days.is_empty() || days.len() == 7 {
                format!("Daily at {time}")
            } else if days == [1, 2, 3, 4, 5] {
                format!("Weekdays at {time}")
            } else {
                let names: Vec<&str> = days
                    .iter()
                    .filter_map(|d| NAMES.get(*d as usize).copied())
                    .collect();
                format!("{} at {time}", names.join(", "))
            }
        }
        _ => String::new(),
    }
}

/// `DeviceToolVersions`: the version a host's tool runs, or why there is none.
fn tool_label(state: Option<&Value>, tool: &str) -> String {
    let Some(tools) = state
        .and_then(|s| s.get("hosts"))
        .and_then(Value::as_array)
        .and_then(|hosts| hosts.iter().find(|h| str_field(h, "kind") == Some("local")))
        .and_then(|host| host.get("tools"))
        .and_then(|tools| tools.get(tool))
    else {
        return "Version unknown".into();
    };
    let installed: Vec<&str> = tools
        .get("installedVersions")
        .and_then(Value::as_array)
        .map(|v| v.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let required = str_field(tools, "requiredVersion");
    let version = str_field(tools, "runningVersion")
        .or(required.filter(|r| installed.contains(r)))
        .or_else(|| {
            installed.iter().copied().max_by(|a, b| {
                let parse =
                    |v: &str| -> Vec<u64> { v.split('.').filter_map(|p| p.parse().ok()).collect() };
                parse(a).cmp(&parse(b))
            })
        });
    match version {
        Some(version) => format!("v{version}"),
        None => "Not installed".into(),
    }
}

impl SettingsView {
    /// The model a selection key resolves to: the setting, else the automatic pick.
    fn resolved_selection(&self, key: &str, cx: &App) -> Option<Value> {
        let value = self.server(key, cx);
        if !value.is_null() {
            return Some(value);
        }
        if key != "defaultModelSelection" {
            return None;
        }
        let config = &self.stores.config.read(cx).config;
        let provider = config
            .picker_providers()
            .into_iter()
            .find(|p| p.available())?;
        let model = provider.default_model()?;
        Some(json!({"instanceId": provider.instance_id, "model": model.slug}))
    }

    /// A settings model picker: a pill with the provider logo and model, and the effort pill.
    pub(super) fn model_pills(&self, id: &'static str, key: &'static str, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let config = &self.stores.config.read(cx).config;
        let selection = self.resolved_selection(key, cx);
        let pill = |id: SharedString| {
            let accent = theme.accent;
            h_flex()
                .id(id)
                .h(px(28.))
                .px(px(9.))
                .gap(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.input)
                .bg(theme.background)
                .shadow(kit::shadow_xs())
                .tw_sm()
                .text_color(theme.foreground)
                .cursor_pointer()
                .hover(move |s| s.bg(accent.opacity(0.5)))
        };
        let mut model_trigger = pill(SharedString::from(format!("{id}-model")));
        match &selection {
            Some(selection) => {
                let driver = config
                    .provider(str_field(selection, "instanceId").unwrap_or_default())
                    .map(|p| p.driver.clone())
                    .unwrap_or_default();
                model_trigger = model_trigger
                    .child(provider_logo(&driver, 16., cx))
                    .child(config.model_label(selection));
            }
            None => model_trigger = model_trigger.child("None"),
        }
        let groups: Vec<ModelGroup> = config
            .picker_providers()
            .into_iter()
            .map(|p| {
                (
                    SharedString::from(p.display_name.clone()),
                    p.models
                        .iter()
                        .filter(|m| !m.is_legacy)
                        .map(|m| {
                            (
                                SharedString::from(p.instance_id.clone()),
                                SharedString::from(m.slug.clone()),
                                SharedString::from(m.name.clone()),
                            )
                        })
                        .collect(),
                )
            })
            .collect();
        let groups = std::rc::Rc::new(groups);
        let stores = self.stores.clone();
        let current = selection.clone();
        let model_menu = Popover::new(SharedString::from(format!("{id}-model-menu")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(model_trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                popup::menu(cx)
                    .id("model-menu-list")
                    .min_w(px(260.))
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .children(groups.iter().flat_map(|(name, models)| {
                        let header = popup::label(name.clone(), cx).into_any_element();
                        let items = models.iter().map(|(instance, slug, label)| {
                            let selected = current.as_ref().is_some_and(|c| {
                                str_field(c, "instanceId") == Some(instance.as_ref())
                                    && str_field(c, "model") == Some(slug.as_ref())
                            });
                            let (stores, popover) = (stores.clone(), popover.clone());
                            let (instance, slug) = (instance.clone(), slug.clone());
                            popup::item(SharedString::from(format!("{instance}/{slug}")), cx)
                                .when(selected, |d| d.bg(theme.foreground.opacity(0.08)))
                                .child(label.clone())
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    patch(
                                        &stores,
                                        json!({ key: {"instanceId": instance.as_ref(), "model": slug.as_ref()} }),
                                    );
                                })
                                .into_any_element()
                        });
                        std::iter::once(header).chain(items).collect::<Vec<_>>()
                    }))
            });
        let effort = selection.as_ref().and_then(|selection| {
            let model = config
                .provider(str_field(selection, "instanceId")?)?
                .model(str_field(selection, "model")?)?;
            let descriptor = model.options.iter().find(|d| {
                matches!(str_field(d, "id"), Some("effort" | "reasoningEffort"))
                    && str_field(d, "type") == Some("select")
            })?;
            let option_id = str_field(descriptor, "id")?.to_owned();
            let label = config.effort_label(selection)?;
            let options: Vec<kit::Choice> = descriptor
                .get("options")?
                .as_array()?
                .iter()
                .filter_map(|o| {
                    Some(choice(
                        str_field(o, "id")?.to_owned(),
                        str_field(o, "label")?.to_owned(),
                    ))
                })
                .collect();
            let current = options
                .iter()
                .find(|o| o.label.as_ref() == label)
                .map(|o| o.value.clone())
                .unwrap_or_default();
            let stores = self.stores.clone();
            let selection = selection.clone();
            Some(
                kit::select(
                    SharedString::from(format!("{id}-effort")),
                    options,
                    current,
                    move |value, _, _| {
                        let mut next = selection.clone();
                        next["options"] = json!([{ "id": option_id, "value": value.as_ref() }]);
                        patch(&stores, json!({ key: next }));
                    },
                )
                .label(label)
                .leading(
                    lucide(Lucide::Gauge)
                        .size(px(16.))
                        .text_color(theme.muted_foreground),
                )
                .width(93.)
                .menu_width(160.),
            )
        });
        h_flex()
            .gap_1p5()
            .child(model_menu)
            .children(effort)
            .into_any_element()
    }

    fn model_row(
        &self,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        key: &'static str,
        cx: &App,
    ) -> Row {
        let value = self.server(key, cx);
        let config = &self.stores.config.read(cx).config;
        let format = |value: &Value| {
            if value.is_null() {
                if key == "defaultModelSelection" {
                    "Automatic".to_owned()
                } else {
                    "Not set".to_owned()
                }
            } else {
                config.model_label(value)
            }
        };
        let stores = self.stores.clone();
        kit::row(id, title)
            .desc(description)
            .marker(self.marker(id, key, &format, cx))
            .reset(!value.is_null(), move |_, _| {
                patch(&stores, json!({ key: null }))
            })
            .control(self.model_pills(id, key, cx))
    }

    pub(super) fn render_threads(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let text = |value: &Value| match value.as_str() {
            Some("") | None => "Empty".to_owned(),
            Some(s) => s.to_owned(),
        };
        let base_dir = kit::row("add-project-starts-in", "Add project starts in")
            .desc("Leave empty to use \"~/\" when the Add Project browser opens.")
            .marker(self.marker(
                "add-project-starts-in",
                "addProjectBaseDirectory",
                &text,
                cx,
            ))
            .control(kit::input_field(&self.add_project_dir, 286., true, cx));
        let modes: Vec<kit::Choice> = RUNTIME_MODES
            .iter()
            .map(|(id, label, hint)| {
                let icon = match *id {
                    "approval-required" => Lucide::Lock,
                    "auto-accept-edits" => Lucide::PenLine,
                    "auto" => Lucide::ShieldCheck,
                    _ => Lucide::ShieldOff,
                };
                choice(*id, *label).icon(icon).hint(*hint)
            })
            .collect();
        let env_mode = self.server("defaultThreadEnvMode", cx);
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let workspace_labels = |value: &Value| match value.as_str() {
            Some("worktree") => "New worktree".to_owned(),
            Some("local") => "Current checkout".to_owned(),
            _ => "Inherit".to_owned(),
        };
        let workspace = kit::row("default-workspace", "Workspace")
            .desc("Where new threads start. Projects and their t3.json can override it.")
            .marker(self.marker(
                "default-workspace",
                "defaultThreadEnvMode",
                &workspace_labels,
                cx,
            ))
            .reset(!env_mode.is_null(), move |_, _| {
                patch(&reset, json!({"defaultThreadEnvMode": null}))
            })
            .select(kit::select(
                "default-workspace",
                vec![
                    choice("local", "Current checkout"),
                    choice("worktree", "New worktree"),
                ],
                env_mode.as_str().unwrap_or("local").to_owned(),
                move |value, _, _| patch(&pick, json!({"defaultThreadEnvMode": value.as_ref()})),
            ));
        let auto_settle_days = self.server("sidebarAutoSettleAfterDays", cx);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        let inactive = kit::row(
            "auto-settle-inactive-threads",
            "Auto-settle inactive threads",
        )
        .desc("Sidebar threads with no activity for this long settle automatically.")
        .marker(self.marker(
            "auto-settle-inactive-threads",
            "sidebarAutoSettleAfterDays",
            &|v: &Value| match v.as_u64() {
                Some(1) => "1 day".into(),
                Some(n) => format!("{n} days"),
                None => "Never".into(),
            },
            cx,
        ))
        .reset(auto_settle_days != json!(7), move |_, _| {
            patch(&reset, json!({"sidebarAutoSettleAfterDays": 7}))
        })
        .control(kit::switch(
            "auto-settle-inactive-threads",
            !auto_settle_days.is_null(),
            true,
            move |on, _, _| {
                patch(
                    &toggle,
                    json!({"sidebarAutoSettleAfterDays": if on { json!(7) } else { Value::Null }}),
                )
            },
            cx,
        ));
        let mut auto_settle = vec![
            self.server_toggle(
                "auto-settle-merged-threads",
                "Auto-settle merged threads",
                "Settle a thread when its pull request merges. Closed pull requests still settle automatically.",
                "sidebarAutoSettleOnMerge",
                cx,
            )
            .into_any_element(),
            inactive.into_any_element(),
        ];
        if let Some(days) = auto_settle_days.as_u64() {
            let pick = self.stores.clone();
            let mut choices: Vec<kit::Choice> = [1u64, 3, 7, 14, 30, 60, 90]
                .into_iter()
                .chain(std::iter::once(days))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|n| {
                    choice(
                        n.to_string(),
                        if n == 1 {
                            "1 day".into()
                        } else {
                            format!("{n} days")
                        },
                    )
                })
                .collect();
            choices.dedup_by(|a, b| a.value == b.value);
            auto_settle.push(
                kit::row(
                    "days-before-auto-settle",
                    "Days of inactivity before auto-settle",
                )
                .desc("Any new activity un-settles a thread automatically.")
                .select(
                    kit::select(
                        "days-before-auto-settle",
                        choices,
                        days.to_string(),
                        move |value, _, _| {
                            if let Ok(days) = value.parse::<u64>() {
                                patch(&pick, json!({"sidebarAutoSettleAfterDays": days}));
                            }
                        },
                    )
                    .width(96.)
                    .menu_width(120.),
                )
                .into_any_element(),
            );
            if self
                .stores
                .config
                .read(cx)
                .config
                .capability("threadAutoSettlementScope")
            {
                auto_settle.push(
                    self.server_toggle(
                        "keep-threads-with-pull-requests",
                        "Keep threads with a PR",
                        "Inactivity does not settle threads with a pull request. Merge and close still do.",
                        "sidebarAutoSettleKeepPullRequests",
                        cx,
                    )
                    .into_any_element(),
                );
            }
        }
        let streaming = self.server("responseStreamingMode", cx);
        let advanced = vec![
            super::threads::title_row(cx),
            self.server_choice(
                "response-streaming",
                "Response streaming",
                if streaming == json!("turn") {
                    "Text appears once the agent finishes its turn."
                } else {
                    "Each paragraph or code block appears as soon as it is complete."
                },
                "responseStreamingMode",
                vec![
                    choice("turn", "Wait for the full response"),
                    choice("paragraph", "Show finished paragraphs"),
                ],
                cx,
            )
            .control_width(224.)
            .into_any_element(),
        ];
        let model_description = if self.server("defaultModelSelection", cx).is_null() {
            "Default model for new threads, selected automatically. Projects can override it."
        } else {
            "Default model for new threads. Projects can override it."
        };
        vec![
            kit::section("New projects")
                .child(base_dir)
                .child(self.server_toggle(
                    "ghq-clone-layout",
                    "Clone into host folders",
                    "Clones go to github.com/owner/repo under the folder above, like ghq.",
                    "ghqCloneLayout",
                    cx,
                ))
                .into_any_element(),
            kit::section("New threads")
                .child(self.model_row("default-model", "Model", model_description, "defaultModelSelection", cx))
                .child(self.model_row(
                    "fallback-model",
                    "Fallback model",
                    "Used for new threads when the default model's provider is out of usage.",
                    "fallbackModelSelection",
                    cx,
                ))
                .child(self.server_choice(
                    "default-permissions",
                    "Permissions",
                    "Default permissions for new threads. Projects can override them.",
                    "defaultRuntimeMode",
                    modes,
                    cx,
                ).control_menu_width(256.))
                .child(workspace)
                .into_any_element(),
            kit::section("Snooze").child(super::threads::snooze_row(cx)).into_any_element(),
            kit::section("Usage limits")
                .child(self.server_toggle(
                    "auto-resume-limited-threads",
                    "Resume after usage limits",
                    "Automatically resume threads when their usage limits reset. You can cancel auto-resume in each thread.",
                    "autoResumeLimitedThreads",
                    cx,
                ))
                .child(self.server_toggle(
                    "snooze-limited-threads",
                    "Snooze until limits reset",
                    "Snooze threads until their usage limits reset. Enable auto-resume to continue the agent after the reset.",
                    "snoozeLimitedThreads",
                    cx,
                ))
                .into_any_element(),
            kit::section("Auto-settle").children(auto_settle).into_any_element(),
            kit::section("Text generation")
                .child(self.model_row(
                    "text-generation-model",
                    "Text generation model",
                    "For thread titles and other generated text. Source control has its own setting. Text generators from Providers also appear here.",
                    "textGenerationModelSelection",
                    cx,
                ))
                .child(self.fold("threads-text-generation", advanced, cx))
                .into_any_element(),
        ]
    }

    pub(super) fn render_browser(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let no_browser = "The native desktop client has no built-in browser yet.";
        let profiles = kit::row("browser-profiles", "Browser profiles")
            .desc("Profiles separate cookies and logins. Incognito data is cleared when the app closes.")
            .control(
                kit::outline_button("add-browser-profile", Some(Lucide::Plus), "Add profile", false, cx)
                    .tooltip(tip(no_browser)),
            )
            .child(
                v_flex()
                    .mt_3()
                    .mb_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .px_3()
                            .py_2()
                            .gap_2()
                            .child(div().tw_sm().text_color(theme.foreground).child("Default"))
                            .child(
                                kit::badge("Default", 12., theme.primary_foreground, theme.primary)
                                    .h(px(18.))
                                    .rounded(px(4.)),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .opacity(0.64)
                                    .child(kit::ghost_icon_button(
                                        "default-profile-options",
                                        Lucide::EllipsisVertical,
                                        24.,
                                        14.,
                                        cx,
                                    ))
                                    .id("default-profile-options-tip")
                                    .tooltip(tip(no_browser)),
                            ),
                    ),
            );
        let advanced = vec![
            self.client_choice(
                "browser-default-zoom",
                "Default browser zoom",
                "Page zoom applied to new browser tabs.",
                "browserDefaultZoomFactor",
                [
                    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5,
                    3.0, 4.0, 5.0,
                ]
                .into_iter()
                .map(|zoom: f64| {
                    choice(
                        json!(zoom).to_string(),
                        format!("{}%", (zoom * 100.).round()),
                    )
                })
                .collect(),
                cx,
            )
            .into_any_element(),
            self.client_choice(
                "browser-default-appearance",
                "Default browser appearance",
                "The color scheme pages are told to prefer. System follows your OS setting.",
                "browserDefaultAppearance",
                vec![
                    choice("system", "System"),
                    choice("light", "Light"),
                    choice("dark", "Dark"),
                ],
                cx,
            )
            .into_any_element(),
        ];
        vec![
            kit::section("Agent access")
                .child(self.server_toggle(
                    "agent-browser-access",
                    "Agent browser access",
                    "Allow agents to use the shared browser. Projects can override it.",
                    "enableAgentBrowserAccess",
                    cx,
                ))
                .into_any_element(),
            kit::section("Browsing")
                .child(profiles)
                .child(self.client_choice(
                    "browser-link-target",
                    "Open links in",
                    "Where links in the chat and terminal open. Hold ⌘ or Ctrl while clicking a link to open it in your default browser either way.",
                    "browserLinkTarget",
                    vec![choice("system", "Your default browser"), choice("app", "T3 Code")],
                    cx,
                ))
                .child(self.client_toggle(
                    "browser-auto-show-floating-preview",
                    "Auto-show floating preview",
                    "Show the floating preview when an agent opens a browser or device unless the agent says otherwise, and when you close the right panel.",
                    "browserAutoShowFloatingPreview",
                    cx,
                ))
                .child(self.client_choice(
                    "browser-search-engine",
                    "Search engine",
                    "What the address bar searches when you type something that isn't a URL.",
                    "browserSearchEngine",
                    vec![
                        choice("duckduckgo", "DuckDuckGo"),
                        choice("google", "Google"),
                        choice("bing", "Bing"),
                        choice("brave", "Brave Search"),
                        choice("kagi", "Kagi"),
                        choice("ecosia", "Ecosia"),
                    ],
                    cx,
                ))
                .child(self.fold("browser-browsing", advanced, cx))
                .into_any_element(),
            kit::section("Recordings")
                .child(self.client_choice(
                    "browser-recording-frame-rate",
                    "Browser recording frame rate",
                    "Maximum recording rate. 30 fps saves CPU and storage; 60 fps is smoother.",
                    "browserRecordingFrameRate",
                    vec![choice("30", "30 fps"), choice("60", "60 fps")],
                    cx,
                ))
                .child(self.client_toggle(
                    "browser-recording-key-presses",
                    "Show key presses in recordings",
                    "Show pressed keys and shortcuts in new recordings. Password fields are excluded.",
                    "browserRecordingShowKeyPresses",
                    cx,
                ))
                .child(self.client_toggle(
                    "browser-recording-mouse-presses",
                    "Show mouse presses in recordings",
                    "Highlight mouse presses and held buttons in new recordings.",
                    "browserRecordingShowMousePresses",
                    cx,
                ))
                .into_any_element(),
        ]
    }

    pub(super) fn render_devices(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let state = self.stream_value(cx);
        let hub_on = self.server("enableDeviceSupport", cx) == json!(true);
        let agent_on = self.server("enableAgentDeviceAccess", cx) == json!(true);
        let version = |tool: &str| {
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(tool_label(state.as_ref(), tool))
        };
        let configure = |payload: Value| {
            let stores = self.stores.clone();
            move |_: bool, _: &mut Window, _: &mut App| {
                stores.client.call("device.configure", payload.clone());
            }
        };
        let hub = kit::row("device-hub", "Use devices")
            .desc(
                h_flex()
                    .flex_wrap()
                    .child("Open simulators and emulators in the Device panel. Hub:\u{a0}")
                    .child(version("hub")),
            )
            .marker(self.marker("device-hub", "enableDeviceSupport", &super::on_off, cx))
            .control(kit::switch(
                "device-hub",
                hub_on,
                true,
                configure(if hub_on {
                    json!({"enabled": false, "agentAccessEnabled": false})
                } else {
                    json!({"enabled": true, "onboardingCompleted": true})
                }),
                cx,
            ));
        let agent = kit::row("agent-device-access", "Agents can use devices")
            .desc(
                h_flex()
                    .flex_wrap()
                    .child(
                        "New agent sessions can open and drive these devices. agent-device:\u{a0}",
                    )
                    .child(version("agent")),
            )
            .marker(self.marker(
                "agent-device-access",
                "enableAgentDeviceAccess",
                &super::on_off,
                cx,
            ))
            .control(kit::switch(
                "agent-device-access",
                agent_on,
                hub_on,
                configure(json!({"agentAccessEnabled": !agent_on})),
                cx,
            ));
        let source =
            |id: SharedString, title: String, tag: Option<&'static str>, description: String| {
                v_flex()
                    .px_4()
                    .py_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(title),
                            )
                            .children(tag.map(|tag| {
                                div()
                                    .px_1()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_size(px(10.))
                                    .line_height(px(14.))
                                    .text_color(theme.muted_foreground)
                                    .child(tag)
                            })),
                    )
                    .child(
                        div()
                            .id(id)
                            .truncate()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(description),
                    )
                    .into_any_element()
            };
        let settings = self.settings(cx).clone();
        let mut sources = vec![source(
            "local-simulators".into(),
            "Local simulators".into(),
            None,
            "Simulators and emulators installed on this environment's machine.".into(),
        )];
        let hosts = |key: &str| {
            settings
                .get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        for host in hosts("deviceHosts") {
            sources.push(source(
                SharedString::from(format!(
                    "ssh-{}",
                    str_field(&host, "id").unwrap_or_default()
                )),
                str_field(&host, "label").unwrap_or("SSH host").to_owned(),
                Some("SSH"),
                str_field(&host, "target").unwrap_or_default().to_owned(),
            ));
        }
        for host in hosts("easDeviceHosts") {
            let number = |key: &str| host.get(key).and_then(Value::as_u64).unwrap_or(0);
            sources.push(source(
                SharedString::from(format!(
                    "eas-{}",
                    str_field(&host, "id").unwrap_or_default()
                )),
                str_field(&host, "label").unwrap_or("Expo").to_owned(),
                Some("EXPO"),
                format!(
                    "Up to {} session(s) at once, each stopped after {} min or {} idle min",
                    number("maxConcurrentSessions"),
                    number("maxMinutes"),
                    number("idleMinutes")
                ),
            ));
        }
        if settings.get("simlockDeviceHostsEnabled") == Some(&json!(true)) {
            for host in hosts("simlockDeviceHosts") {
                let gateway = str_field(&host, "gatewayUrl").unwrap_or_default();
                let gateway = gateway
                    .strip_prefix("https://")
                    .or_else(|| gateway.strip_prefix("http://"))
                    .unwrap_or(gateway);
                sources.push(source(
                    SharedString::from(format!(
                        "simlock-{}",
                        str_field(&host, "id").unwrap_or_default()
                    )),
                    str_field(&host, "label").unwrap_or("Simlock").to_owned(),
                    Some("SIMLOCK"),
                    gateway.to_owned(),
                ));
            }
        }
        let add_source = kit::outline_button(
            "add-device-source",
            Some(Lucide::Plus),
            "Add source",
            false,
            cx,
        )
        .child(
            lucide(Lucide::ChevronDown)
                .size(px(14.))
                .text_color(theme.muted_foreground),
        )
        .tooltip(tip(
            "Adding device sources is not available in the native desktop client yet.",
        ));
        vec![
            kit::section("Devices")
                .child(hub)
                .child(agent)
                .into_any_element(),
            kit::section("Device sources")
                .header_action(add_source)
                .children(sources)
                .into_any_element(),
        ]
    }

    pub(super) fn render_scheduled_tasks(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let state = self.stream_value(cx);
        let empty = |title: &'static str, description: String| {
            kit::row("scheduled-tasks-empty", title)
                .desc(description)
                .into_any_element()
        };
        let rows: Vec<AnyElement> = match state
            .as_ref()
            .and_then(|s| s.get("tasks"))
            .and_then(Value::as_array)
        {
            None if self.stores.shell.read(cx).connection
                != crate::state::Connection::Connected =>
            {
                vec![empty(
                    "Environment disconnected",
                    format!(
                        "Reconnect {} to view its scheduled tasks.",
                        self.environment_label(cx)
                    ),
                )]
            }
            None => vec![empty("Loading scheduled tasks…", String::new())],
            Some(tasks) if tasks.is_empty() => vec![empty(
                "No scheduled tasks",
                "No tasks match this environment and project selection.".into(),
            )],
            Some(tasks) => tasks
                .iter()
                .map(|task| {
                    let id = str_field(task, "id").unwrap_or_default().to_owned();
                    let title = str_field(task, "title")
                        .unwrap_or("Untitled task")
                        .to_owned();
                    let enabled = task
                        .get("enabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let schedule = task.get("schedule").map(schedule_label).unwrap_or_default();
                    let phase = if let Some(reason) = str_field(task, "blockedByPolicy") {
                        reason.to_owned()
                    } else if !enabled {
                        "Paused".into()
                    } else if task.pointer("/schedule/type").and_then(Value::as_str)
                        == Some("webhook")
                    {
                        "Listening".into()
                    } else if let Some(next) = str_field(task, "nextRunAt") {
                        format!("Next run {}", relative(next))
                    } else {
                        "Not scheduled".into()
                    };
                    let badge = match str_field(task, "lastRunStatus") {
                        Some("running") => Some(("Running", extra.info_foreground)),
                        Some("succeeded") => Some(("Succeeded", extra.success_foreground)),
                        Some("failed") => Some(("Failed", extra.error_foreground)),
                        _ => None,
                    };
                    let status =
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(format!("{schedule} · {phase}"))
                            .children(badge.map(|(label, color)| {
                                kit::badge(label, 11., color, color.opacity(0.1))
                            }))
                            .children(str_field(task, "lastRunError").map(|error| {
                                div().text_color(theme.danger).child(error.to_owned())
                            }));
                    let stores = self.stores.clone();
                    let toggle_id = id.clone();
                    let toggle = kit::switch(
                        SharedString::from(format!("enable-task-{id}")),
                        enabled,
                        true,
                        move |enabled, _, _| {
                            stores.client.call(
                                "scheduledTasks.setEnabled",
                                json!({"id": toggle_id, "enabled": enabled}),
                            );
                        },
                        cx,
                    );
                    kit::row(format!("task-{id}"), title.clone())
                        .desc(
                            div()
                                .line_clamp(2)
                                .child(str_field(task, "prompt").unwrap_or_default().to_owned()),
                        )
                        .status(status)
                        .control(
                            h_flex()
                                .gap_2()
                                .child(toggle)
                                .child(self.task_menu(&id, &title, task, cx)),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        vec![
            kit::section("Scheduled tasks")
                .plain()
                .header_action(
                    div()
                        .opacity(0.64)
                        .child(kit::ghost_button(
                            "new-task",
                            Some(Lucide::Plus),
                            12.,
                            "New task",
                            cx,
                        ))
                        .id("new-task-tip")
                        .tooltip(tip(
                            "Creating tasks is not available in the native desktop client yet.",
                        )),
                )
                .child(
                    kit::section(self.environment_label(cx))
                        .hidden_title()
                        .children(rows),
                )
                .into_any_element(),
        ]
    }

    fn task_menu(&self, id: &str, title: &str, task: &Value, cx: &App) -> AnyElement {
        let webhook = task.pointer("/schedule/type").and_then(Value::as_str) == Some("webhook");
        let trigger = kit::ghost_icon_button(
            SharedString::from(format!("task-actions-{id}")),
            Lucide::Ellipsis,
            28.,
            16.,
            cx,
        );
        let (id, title, stores) = (id.to_owned(), title.to_owned(), self.stores.clone());
        Popover::new(SharedString::from(format!("task-menu-{id}")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                let (run_id, delete_id, run_stores, delete_stores) =
                    (id.clone(), id.clone(), stores.clone(), stores.clone());
                let (run_popover, delete_popover) = (popover.clone(), popover.clone());
                let title = title.clone();
                popup::menu(cx)
                    .when(!webhook, |menu| {
                        menu.child(
                            popup::item("run-now", cx)
                                .child(
                                    lucide(Lucide::Play)
                                        .size(px(16.))
                                        .text_color(theme.muted_foreground),
                                )
                                .child("Run now")
                                .on_click(move |_, window, cx| {
                                    run_popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    run_stores
                                        .client
                                        .call("scheduledTasks.runNow", json!({"id": run_id}));
                                }),
                        )
                    })
                    .child(div().my_1().h_px().bg(theme.border))
                    .child(
                        popup::item("delete-task", cx)
                            .text_color(theme.danger)
                            .child(lucide(Lucide::Trash).size(px(16.)))
                            .child("Delete")
                            .on_click(move |_, window, cx| {
                                delete_popover.update(cx, |state, cx| state.dismiss(window, cx));
                                let answer = window.prompt(
                                    PromptLevel::Warning,
                                    &format!("Delete \"{title}\"?"),
                                    Some("This cannot be undone."),
                                    &["Delete", "Cancel"],
                                    cx,
                                );
                                let (stores, id) = (delete_stores.clone(), delete_id.clone());
                                cx.spawn(async move |_| {
                                    if answer.await == Ok(0) {
                                        stores
                                            .client
                                            .call("scheduledTasks.delete", json!({"id": id}));
                                    }
                                })
                                .detach();
                            }),
                    )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{schedule_label, tool_label};
    use serde_json::Value;

    #[test]
    fn schedules_read_like_the_web() {
        let label = |raw: &str| schedule_label(&serde_json::from_str(raw).unwrap());
        assert_eq!(
            label(r#"{"type": "interval", "everyMs": 900000}"#),
            "Every 15 min"
        );
        assert_eq!(
            label(r#"{"type": "interval", "everyMs": 90000}"#),
            "Every 90 sec"
        );
        assert_eq!(
            label(r#"{"type": "fixed_time", "timeOfDay": "09:00", "weekdays": [5, 1, 2, 3, 4]}"#),
            "Weekdays at 9:00 AM"
        );
        assert_eq!(
            label(r#"{"type": "fixed_time", "timeOfDay": "18:30", "weekdays": [1, 3]}"#),
            "Mon, Wed at 6:30 PM"
        );
        assert_eq!(label(r#"{"type": "webhook"}"#), "On webhook");
    }

    #[test]
    fn device_tools_report_their_version() {
        let state: Value = serde_json::from_str(
            r#"{"hosts": [{"kind": "local", "tools": {
                "hub": {"requiredVersion": "1.2.0", "installedVersions": ["1.0.0", "1.2.0"], "runningVersion": null},
                "agent": {"requiredVersion": "2.0.0", "installedVersions": [], "runningVersion": null}
            }}]}"#,
        )
        .unwrap();
        assert_eq!(tool_label(Some(&state), "hub"), "v1.2.0");
        assert_eq!(tool_label(Some(&state), "agent"), "Not installed");
        assert_eq!(tool_label(None, "hub"), "Version unknown");
    }
}
