//! The Agents pages: Threads, Browser, Devices and Scheduled tasks (`SettingsPanels.tsx`,
//! `IntegrationsSettings.tsx`, `DeviceSourcesSettings.tsx`, `ScheduledTasksSettings.tsx`).
//! Providers lives in `providers/`.

use crate::i18n::{t, t_with};
use crate::ui::settings::kit::jsx;
use super::kit::{self, Row, choice};
use super::{SettingsView, patch};
use crate::model::config::RUNTIME_MODES;
use crate::model::str_field;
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

/// `DeviceToolVersions`: the version a host's tool runs, or why there is none.
fn tool_label(state: Option<&Value>, tool: &str) -> String {
    let Some(tools) = state
        .and_then(|s| s.get("hosts"))
        .and_then(Value::as_array)
        .and_then(|hosts| hosts.iter().find(|h| str_field(h, "kind") == Some("local")))
        .and_then(|host| host.get("tools"))
        .and_then(|tools| tools.get(tool))
    else {
        return t("Version unknown");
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
        None => t("Not installed"),
    }
}

/// `{count} day(s)`, as the inheritance marker formats day counts.
fn days_label(count: u64) -> String {
    t_with(
        "{count, plural, one {{count} day} other {{count} days}}",
        &[("count", &crate::i18n::number(count))],
    )
}

/// What picking a model or effort does with the new selection.
pub(super) type SelectionChange = std::rc::Rc<dyn Fn(Value, &mut App)>;

/// A pill with the provider logo and model, and the effort pill (`ProviderModelPicker` with
/// `TraitsPicker` at the settings trigger size). `effort` hides the effort pill.
pub(super) fn model_picker(
    id: SharedString,
    selection: Option<Value>,
    enabled: bool,
    effort: bool,
    on_change: SelectionChange,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let stores = crate::state::Stores::get(cx);
    let config = &stores.config.read(cx).config;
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
            .when(enabled, |d| {
                d.cursor_pointer().hover(move |s| s.bg(accent.opacity(0.5)))
            })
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
        None => model_trigger = model_trigger.child(t("None")),
    }
    if !enabled {
        return h_flex()
            .child(div().opacity(0.64).child(model_trigger))
            .into_any_element();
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
    let current = selection.clone();
    let pick = on_change.clone();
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
                        let (pick, popover) = (pick.clone(), popover.clone());
                        let (instance, slug) = (instance.clone(), slug.clone());
                        popup::item(SharedString::from(format!("{instance}/{slug}")), cx)
                            .when(selected, |d| d.bg(theme.foreground.opacity(0.08)))
                            .child(label.clone())
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                pick(
                                    json!({"instanceId": instance.as_ref(), "model": slug.as_ref()}),
                                    cx,
                                );
                            })
                            .into_any_element()
                    });
                    std::iter::once(header).chain(items).collect::<Vec<_>>()
                }))
        });
    let effort = selection.as_ref().filter(|_| effort).and_then(|selection| {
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
        let selection = selection.clone();
        let on_change = on_change.clone();
        Some(
            kit::select(
                SharedString::from(format!("{id}-effort")),
                options,
                current,
                move |value, _, cx| {
                    let mut next = selection.clone();
                    next["options"] = json!([{ "id": option_id, "value": value.as_ref() }]);
                    on_change(next, cx);
                },
            )
            .label(label)
            .leading(
                lucide(Lucide::Gauge)
                    .size(px(16.))
                    .text_color(theme.muted_foreground),
            )
            .fit_width()
            .menu_width(160.),
        )
    });
    h_flex()
        .flex_wrap()
        .gap_1p5()
        .child(model_menu)
        .children(effort)
        .into_any_element()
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

    /// A settings model picker for a server setting.
    pub(super) fn model_pills(&self, id: &'static str, key: &'static str, cx: &App) -> AnyElement {
        let stores = self.stores.clone();
        model_picker(
            SharedString::from(id),
            self.resolved_selection(key, cx),
            true,
            true,
            std::rc::Rc::new(move |selection, _| patch(&stores, json!({ key: selection }))),
            cx,
        )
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
                    t("Automatic")
                } else {
                    t("Not set")
                }
            } else {
                config.model_label(value)
            }
        };
        let stores = self.stores.clone();
        kit::row(id, t(title))
            .desc(t(description))
            .marker(self.marker(id, key, &format, cx))
            .reset(!value.is_null(), move |_, _| {
                patch(&stores, json!({ key: null }))
            })
            .control(self.model_pills(id, key, cx))
    }

    pub(super) fn render_threads(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let text = |value: &Value| match value.as_str() {
            Some("") | None => t("Empty"),
            Some(s) => s.to_owned(),
        };
        let base_dir = kit::row("add-project-starts-in", t("Add project starts in"))
            .desc(t("Leave empty to use \"~/\" when the Add Project browser opens."))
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
                choice(*id, kit::runtime_mode_label(label)).icon(icon).hint(t(hint))
            })
            .collect();
        let env_mode = self.server("defaultThreadEnvMode", cx);
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let workspace_labels = |value: &Value| match value.as_str() {
            Some("worktree") => t("New worktree"),
            Some("local") => t("Current checkout"),
            _ => t("Inherit"),
        };
        let workspace = kit::row("default-workspace", t("Workspace"))
            .desc(t("Where new threads start. Projects and their t3.json can override it."))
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
                    choice("local", t("Current checkout")),
                    choice("worktree", t("New worktree")),
                ],
                env_mode.as_str().unwrap_or("local").to_owned(),
                move |value, _, _| patch(&pick, json!({"defaultThreadEnvMode": value.as_ref()})),
            ));
        let auto_settle_days = self.server("sidebarAutoSettleAfterDays", cx);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        let inactive = kit::row(
            "auto-settle-inactive-threads",
            t("Auto-settle inactive threads"),
        )
        .desc(t("Sidebar threads with no activity for this long settle automatically."))
        .marker(self.marker(
            "auto-settle-inactive-threads",
            "sidebarAutoSettleAfterDays",
            &|v: &Value| match v.as_u64() {
                Some(n) => days_label(n),
                None => t("Never"),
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
                t("Settle a thread when its pull request merges. Closed pull requests still settle automatically."),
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
                .map(|n| choice(n.to_string(), days_label(n)))
                .collect();
            choices.dedup_by(|a, b| a.value == b.value);
            auto_settle.push(
                kit::row(
                    "days-before-auto-settle",
                    t("Days of inactivity before auto-settle"),
                )
                .desc(t("Any new activity un-settles a thread automatically."))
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
                        t("Inactivity does not settle threads with a pull request. Merge and close still do."),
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
                t(if streaming == json!("turn") {
                    "Text appears once the agent finishes its turn."
                } else {
                    "Each paragraph or code block appears as soon as it is complete."
                }),
                "responseStreamingMode",
                vec![
                    choice("turn", t("Wait for the full response")),
                    choice("paragraph", t("Show finished paragraphs")),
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
            kit::section(t("New projects"))
                .child(base_dir)
                .child(self.server_toggle(
                    "ghq-clone-layout",
                    "Clone into host folders",
                    t("Clones go to github.com/owner/repo under the folder above, like ghq."),
                    "ghqCloneLayout",
                    cx,
                ))
                .into_any_element(),
            kit::section(t("New threads"))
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
                    t("Default permissions for new threads. Projects can override them."),
                    "defaultRuntimeMode",
                    modes,
                    cx,
                ).control_menu_width(256.))
                .child(workspace)
                .into_any_element(),
            kit::section(t("Snooze")).child(super::threads::snooze_row(cx)).into_any_element(),
            kit::section(t("Usage limits"))
                .child(self.server_toggle(
                    "auto-resume-limited-threads",
                    "Resume after usage limits",
                    t("Automatically resume threads when their usage limits reset. You can cancel auto-resume in each thread."),
                    "autoResumeLimitedThreads",
                    cx,
                ))
                .child(self.server_toggle(
                    "snooze-limited-threads",
                    "Snooze until limits reset",
                    t("Snooze threads until their usage limits reset. Enable auto-resume to continue the agent after the reset."),
                    "snoozeLimitedThreads",
                    cx,
                ))
                .into_any_element(),
            kit::section(t("Auto-settle")).children(auto_settle).into_any_element(),
            kit::section(t("Text generation"))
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
        let profiles = kit::row("browser-profiles", t("Browser profiles"))
            .desc(t("Profiles separate cookies and logins. Incognito data is cleared when the app closes."))
            .control(
                kit::outline_button("add-browser-profile", Some(Lucide::Plus), jsx("Add profile"), false, cx)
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
                            .child(div().tw_sm().text_color(theme.foreground).child(t("Default")))
                            .child(
                                kit::badge(t("Default"), 12., theme.primary_foreground, theme.primary)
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
                t("Page zoom applied to new browser tabs."),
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
                t("The color scheme pages are told to prefer. System follows your OS setting."),
                "browserDefaultAppearance",
                vec![
                    choice("system", t("System")),
                    choice("light", t("Light")),
                    choice("dark", t("Dark")),
                ],
                cx,
            )
            .into_any_element(),
        ];
        vec![
            kit::section(t("Agent access"))
                .child(self.server_toggle(
                    "agent-browser-access",
                    "Agent browser access",
                    t("Allow agents to use the shared browser. Projects can override it."),
                    "enableAgentBrowserAccess",
                    cx,
                ))
                .into_any_element(),
            kit::section(t("Browsing"))
                .child(profiles)
                .child(self.client_choice(
                    "browser-link-target",
                    "Open links in",
                    t("Where links in the chat and terminal open. Hold ⌘ or Ctrl while clicking a link to open it in your default browser either way."),
                    "browserLinkTarget",
                    vec![choice("system", t("Your default browser")), choice("app", "T3 Code")],
                    cx,
                ))
                .child(self.client_toggle(
                    "browser-auto-show-floating-preview",
                    "Auto-show floating preview",
                    t("Show the floating preview when an agent opens a browser or device unless the agent says otherwise, and when you close the right panel."),
                    "browserAutoShowFloatingPreview",
                    cx,
                ))
                .child(self.client_choice(
                    "browser-search-engine",
                    "Search engine",
                    t("What the address bar searches when you type something that isn't a URL."),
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
            kit::section(t("Recordings"))
                .child(self.client_choice(
                    "browser-recording-frame-rate",
                    "Browser recording frame rate",
                    t("Maximum recording rate. 30 fps saves CPU and storage; 60 fps is smoother."),
                    "browserRecordingFrameRate",
                    vec![choice("30", "30 fps"), choice("60", "60 fps")],
                    cx,
                ))
                .child(self.client_toggle(
                    "browser-recording-key-presses",
                    "Show key presses in recordings",
                    t("Show pressed keys and shortcuts in new recordings. Password fields are excluded."),
                    "browserRecordingShowKeyPresses",
                    cx,
                ))
                .child(self.client_toggle(
                    "browser-recording-mouse-presses",
                    "Show mouse presses in recordings",
                    t("Highlight mouse presses and held buttons in new recordings."),
                    "browserRecordingShowMousePresses",
                    cx,
                ))
                .into_any_element(),
        ]
    }

    pub(super) fn render_devices(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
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
        let hub = kit::row("device-hub", t("Use devices"))
            .desc(
                h_flex()
                    .flex_wrap()
                    .children(kit::rich_children(
                        "Open simulators and emulators in the Device panel. Hub: <DeviceToolVersions/>",
                        |_| version("hub").into_any_element(),
                    )),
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
        let agent = kit::row("agent-device-access", t("Agents can use devices"))
            .desc(
                h_flex()
                    .flex_wrap()
                    .children(kit::rich_children(
                        "New agent sessions can open and drive these devices. agent-device: <DeviceToolVersions/>",
                        |_| version("agent").into_any_element(),
                    )),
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
        vec![
            kit::section(t("Devices"))
                .child(hub)
                .child(agent)
                .into_any_element(),
            self.render_device_sources(cx),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::tool_label;
    use serde_json::Value;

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
