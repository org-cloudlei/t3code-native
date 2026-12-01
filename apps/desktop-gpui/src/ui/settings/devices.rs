//! Device sources (`DeviceSourcesSettings.tsx`): every source the environment can open devices
//! from, with how it stands and which platforms it offers, and `DeviceHostEditor` for a machine
//! over SSH (`deviceHostsSettings.logic.ts`, `deviceHostConnectionChecks.ts`). The Expo and
//! Simlock editors are in [`eas`] and [`simlock`].

mod eas;
mod fields;
mod simlock;
pub(crate) mod token;

use crate::environment::EnvId;
use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::SettingsView;
use super::form;
use super::kit;
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::rc::Rc;

/// `SshDeviceHostConfig` as the editor's draft parses it: `None` when the server would refuse it.
pub fn parse_ssh_host(id: &str, label: &str, target: &str, identity: &str, port: &str) -> Option<Value> {
    let target = target.trim();
    let label = label.trim();
    let label = if label.is_empty() { target } else { label };
    let valid_target = target
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace() && c != '-')
        && !target.chars().any(char::is_whitespace);
    if label.is_empty() || !valid_target {
        return None;
    }
    let mut host = json!({"kind": "ssh", "id": id, "label": label, "target": target});
    if !identity.trim().is_empty() {
        host["identityFile"] = json!(identity.trim());
    }
    let port = port.trim();
    if !port.is_empty() {
        let port: u32 = port.parse().ok().filter(|p| (1..=65535).contains(p))?;
        host["port"] = json!(port);
    }
    Some(host)
}

fn same_destination(a: &Value, b: &Value) -> bool {
    a.get("target") == b.get("target")
        && a.get("port") == b.get("port")
        && a.get("identityFile") == b.get("identityFile")
}

/// `updateDeviceHosts`: adds, replaces or removes one SSH host, matched by id, else by where
/// it connects.
pub fn update_device_hosts(hosts: &[Value], host: &Value, remove: bool, original: &Value) -> Result<Vec<Value>, String> {
    let find_destination = |destination: &Value| -> Result<Option<&Value>, String> {
        let matches: Vec<&Value> = hosts.iter().filter(|c| same_destination(c, destination)).collect();
        if matches.len() > 1 {
            return Err(
                t("Multiple hosts match this SSH destination. Select the environment to edit its hosts."),
            );
        }
        Ok(matches.first().copied())
    };
    let existing = match hosts.iter().find(|c| c.get("id") == original.get("id")) {
        Some(found) => Some(found),
        None => match find_destination(original)? {
            Some(found) => Some(found),
            None if !remove => find_destination(host)?,
            None => None,
        },
    };
    let existing_id = existing.and_then(|e| e.get("id")).cloned();
    if remove {
        return Ok(hosts
            .iter()
            .filter(|c| existing_id.is_none() || c.get("id") != existing_id.as_ref())
            .cloned()
            .collect());
    }
    Ok(match existing_id {
        Some(id) => hosts
            .iter()
            .map(|c| {
                if c.get("id") == Some(&id) {
                    let mut next = host.clone();
                    next["id"] = id.clone();
                    next
                } else {
                    c.clone()
                }
            })
            .collect(),
        None => hosts.iter().cloned().chain(std::iter::once(host.clone())).collect(),
    })
}

/// One `SourceStatus`: in progress, a warning or an error.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tone {
    Pending,
    Warning,
    Error,
}

struct Status {
    tone: Tone,
    label: String,
    detail: Option<String>,
    action: Option<(&'static str, Value)>,
}

/// `hostStatus`: what a configured host is doing, when it is not simply working.
fn host_status(state: Option<&Value>, host_id: &str) -> Option<Status> {
    let Some(state) = state else {
        return Some(Status {
            tone: Tone::Pending,
            label: t("Loading"),
            detail: None,
            action: None,
        });
    };
    let status = state.get("hostStatuses").and_then(|s| s.get(host_id))?;
    let detail = str_field(status, "detail").map(str::to_owned);
    match str_field(status, "status") {
        Some("ready") => {
            let incomplete: Vec<&str> = ["ios", "android"]
                .into_iter()
                .filter(|platform| {
                    status
                        .get("incompletePlatforms")
                        .and_then(Value::as_array)
                        .is_some_and(|p| p.iter().any(|v| v.as_str() == Some(platform)))
                        || (*platform == "android"
                            && status.get("androidDiscoveryIncomplete").and_then(Value::as_bool) == Some(true))
                })
                .collect();
            let label = match incomplete.as_slice() {
                [] => return None,
                ["ios"] => "iOS list may be incomplete",
                ["android"] => "Android list may be incomplete",
                _ => "Device list may be incomplete",
            };
            Some(Status {
                tone: Tone::Warning,
                label: t(label),
                detail,
                action: None,
            })
        }
        Some("installing" | "starting") => Some(Status {
            tone: Tone::Pending,
            label: t("Starting"),
            detail,
            action: None,
        }),
        Some("failed") => Some(Status {
            tone: Tone::Error,
            label: t_ctx("Failed", "device host status"),
            detail,
            action: None,
        }),
        _ => None,
    }
}

/// A host's platforms; Expo and Simlock summaries travel as `easHosts` and `simlockHosts`.
fn host_platforms(state: Option<&Value>, host_id: &str) -> Option<Vec<Value>> {
    let state = state?;
    ["hosts", "easHosts", "simlockHosts"]
        .iter()
        .filter_map(|key| state.get(*key).and_then(Value::as_array))
        .flatten()
        .find(|h| str_field(h, "id") == Some(host_id))?
        .get("platforms")?
        .as_array()
        .cloned()
}

/// What a row's Edit or More menu item does.
type RowAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// The open host editor.
enum Editor {
    Ssh(Entity<HostEditor>),
    Eas(Entity<eas::EasEditor>),
    Simlock(Entity<simlock::SimlockEditor>),
}

impl Editor {
    fn element(&self) -> AnyElement {
        match self {
            Editor::Ssh(editor) => editor.clone().into_any_element(),
            Editor::Eas(editor) => editor.clone().into_any_element(),
            Editor::Simlock(editor) => editor.clone().into_any_element(),
        }
    }

    /// A refused save leaves the editor open to try again.
    fn unbusy(&self, cx: &mut App) {
        match self {
            Editor::Ssh(editor) => editor.update(cx, |editor, cx| {
                editor.busy = false;
                cx.notify();
            }),
            Editor::Eas(editor) => editor.update(cx, |editor, cx| {
                editor.busy = false;
                cx.notify();
            }),
            Editor::Simlock(editor) => editor.update(cx, |editor, cx| {
                editor.busy = false;
                cx.notify();
            }),
        }
    }
}

/// What the page keeps: the open editor and the hosts being tested.
#[derive(Default)]
pub(super) struct DevicesState {
    editor: Option<(Editor, Subscription)>,
    testing: HashSet<String>,
    busy: bool,
}

impl SettingsView {
    fn device_hosts(&self, cx: &App) -> Vec<Value> {
        self.settings(cx)
            .get("deviceHosts")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// Writes one settings patch; a refusal says so in a toast titled `failure`.
    fn write_device_settings(&mut self, patch: Value, failure: &'static str, close: bool, cx: &mut Context<Self>) {
        self.devices.busy = true;
        cx.notify();
        let reply = self
            .stores
            .client
            .call_with_reply("server.updateSettings", json!({"patch": patch}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.devices.busy = false;
                match result {
                    Ok(_) if close => this.devices.editor = None,
                    Ok(_) => {}
                    Err(error) => {
                        if let Some((editor, _)) = &this.devices.editor {
                            editor.unbusy(cx);
                        }
                        let label = this.environment_label(cx);
                        this.stores.show_toast(
                            Toast::error(t(failure)).error_description(format!(
                                "{label}: {}",
                                crate::model::vcs::error_message(&error)
                            )),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_ssh_host(&mut self, host: Value, original: Value, remove: bool, cx: &mut Context<Self>) {
        match update_device_hosts(&self.device_hosts(cx), &host, remove, &original) {
            Ok(hosts) => self.write_device_settings(
                json!({"deviceHosts": hosts}),
                if remove {
                    "Device host not removed everywhere"
                } else {
                    "Device host not saved everywhere"
                },
                !remove,
                cx,
            ),
            Err(error) => {
                self.stores
                    .show_toast(Toast::error(t("Device host not saved")).error_description(error), cx);
            }
        }
    }

    fn remove_listed(&mut self, key: &'static str, id: String, failure: &'static str, cx: &mut Context<Self>) {
        let hosts: Vec<Value> = self
            .settings(cx)
            .get(key)
            .and_then(Value::as_array)
            .map(|hosts| hosts.iter().filter(|h| str_field(h, "id") != Some(id.as_str())).cloned().collect())
            .unwrap_or_default();
        let mut patch = Map::new();
        patch.insert(key.into(), json!(hosts));
        self.write_device_settings(Value::Object(patch), failure, false, cx);
    }

    pub(super) fn open_host_editor(&mut self, host: Option<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.environment_label(cx);
        let editor = cx.new(|cx| HostEditor::new(host, label, window, cx));
        let subscription = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            match event {
                HostEvent::Close => this.devices.editor = None,
                HostEvent::Save { host, original } => {
                    this.save_ssh_host(host.clone(), original.clone(), false, cx);
                }
            }
            this.focus.focus(window, cx);
            cx.notify();
        });
        let focus = editor.read(cx).focus.clone();
        focus.focus(window, cx);
        self.devices.editor = Some((Editor::Ssh(editor), subscription));
        cx.notify();
    }

    fn listed_hosts(&self, key: &str, cx: &App) -> Vec<Value> {
        self.settings(cx).get(key).and_then(Value::as_array).cloned().unwrap_or_default()
    }

    /// `saveEas`.
    fn save_eas_host(&mut self, host: Value, keep_token: bool, cx: &mut Context<Self>) {
        let hosts = eas::update_eas_hosts(&self.listed_hosts("easDeviceHosts", cx), &host, false, keep_token);
        self.write_device_settings(json!({"easDeviceHosts": hosts}), "Expo host not saved everywhere", true, cx);
    }

    /// The environments a Simlock host saves to (`members`): the scope's one, else every
    /// connected one, each with its own hosts and secret sources.
    fn simlock_members(&self, cx: &App) -> Vec<simlock::Member> {
        let mut environments = match self.scope_environment() {
            Some(env) => vec![env.clone()],
            None => super::scope::write_targets(&self.stores),
        };
        if environments.is_empty() {
            environments.push(self.stores.client.route(None));
        }
        let views = self.base_stores.environment_views(cx);
        environments.sort_by_key(|env| views.iter().position(|view| view.id == *env).unwrap_or(usize::MAX));
        environments
            .into_iter()
            .map(|environment| {
                let config = self.base_stores.config_for(&environment, cx);
                let config = &config.read(cx).config;
                simlock::Member {
                    label: views
                        .iter()
                        .find(|view| view.id == environment)
                        .map_or_else(|| config.environment_label(), |view| super::scope::label(view, &views)),
                    hosts: config.settings.get("simlockDeviceHosts").and_then(Value::as_array).cloned().unwrap_or_default(),
                    sources: super::providers::form::secret_sources_in(config),
                    environment,
                }
            })
            .collect()
    }

    /// `saveSimlock`: each environment's host list, with the shared fields and its own token.
    fn save_simlock_host(&mut self, host: Value, tokens: Vec<(EnvId, token::Entry)>, cx: &mut Context<Self>) {
        let members = self.simlock_members(cx);
        let environments: Vec<simlock::HostEnvironment> = members
            .iter()
            .map(|member| simlock::HostEnvironment { environment_id: member.environment.as_str(), hosts: &member.hosts })
            .collect();
        let tokens: Vec<(&str, token::Entry)> = tokens.iter().map(|(env, entry)| (env.as_str(), entry.clone())).collect();
        let Ok(plan) = simlock::plan_simlock_save(&environments, &host, &tokens) else { return };
        let patches = members
            .iter()
            .zip(plan)
            .map(|(member, (_, hosts))| (member.environment.clone(), member.label.clone(), json!({"simlockDeviceHosts": hosts})))
            .collect();
        self.write_environment_patches(patches, "Simlock host not saved everywhere", cx);
    }

    /// `removeSimlock`: the host leaves every environment that holds it.
    fn remove_simlock_host(&mut self, id: String, cx: &mut Context<Self>) {
        let patches = self
            .simlock_members(cx)
            .into_iter()
            .filter(|member| member.hosts.iter().any(|h| str_field(h, "id") == Some(id.as_str())))
            .map(|member| {
                let hosts: Vec<&Value> = member.hosts.iter().filter(|h| str_field(h, "id") != Some(id.as_str())).collect();
                (member.environment, member.label, json!({"simlockDeviceHosts": hosts}))
            })
            .collect();
        self.write_environment_patches(patches, "Simlock host not removed everywhere", cx);
    }

    /// `write`: one settings patch per environment; the ones that refused are named in a toast
    /// titled `failure`, and the editor stays open.
    fn write_environment_patches(&mut self, patches: Vec<(EnvId, String, Value)>, failure: &'static str, cx: &mut Context<Self>) {
        self.devices.busy = true;
        cx.notify();
        let replies: Vec<_> = patches
            .into_iter()
            .map(|(env, label, patch)| {
                let reply = self.stores.client.on(&env).call_with_reply("server.updateSettings", json!({"patch": patch}));
                (label, reply)
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let mut failed = Vec::new();
            for (label, reply) in replies {
                if let Err(error) = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into())) {
                    failed.push(format!("{label}: {}", crate::model::vcs::error_message(&error)));
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.devices.busy = false;
                if failed.is_empty() {
                    this.devices.editor = None;
                } else {
                    if let Some((editor, _)) = &this.devices.editor {
                        editor.unbusy(cx);
                    }
                    this.stores.show_toast(Toast::error(t(failure)).error_description(failed.join("\n")), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_eas_editor(&mut self, host: Option<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let is_new = host.is_none();
        let host = host.unwrap_or_else(|| eas::new_eas_host(&uuid::Uuid::new_v4().to_string()));
        let sources = super::providers::form::secret_sources(&self.stores, cx);
        let editor = cx.new(|cx| eas::EasEditor::new(host, is_new, sources, window, cx));
        let subscription = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            match event {
                eas::EasEvent::Close => this.devices.editor = None,
                eas::EasEvent::Save { host, keep_token } => this.save_eas_host(host.clone(), *keep_token, cx),
            }
            this.focus.focus(window, cx);
            cx.notify();
        });
        editor.read(cx).focus.clone().focus(window, cx);
        self.devices.editor = Some((Editor::Eas(editor), subscription));
        cx.notify();
    }

    fn open_simlock_editor(&mut self, host: Option<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let is_new = host.is_none();
        let host = host.unwrap_or_else(|| simlock::new_simlock_host(&uuid::Uuid::new_v4().to_string()));
        let members = self.simlock_members(cx);
        let editor = cx.new(|cx| simlock::SimlockEditor::new(host, is_new, members, window, cx));
        let subscription = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            match event {
                simlock::SimlockEvent::Close => this.devices.editor = None,
                simlock::SimlockEvent::Save { host, tokens } => this.save_simlock_host(host.clone(), tokens.clone(), cx),
            }
            this.focus.focus(window, cx);
            cx.notify();
        });
        editor.read(cx).focus.clone().focus(window, cx);
        self.devices.editor = Some((Editor::Simlock(editor), subscription));
        cx.notify();
    }

    pub(super) fn render_device_editor(&self) -> Option<AnyElement> {
        let (editor, _) = self.devices.editor.as_ref()?;
        Some(editor.element())
    }

    /// `testSsh`: checks the host from this environment and says how it went.
    fn test_ssh_host(&mut self, host: Value, cx: &mut Context<Self>) {
        let id = str_field(&host, "id").unwrap_or_default().to_owned();
        if !self.devices.testing.insert(id.clone()) {
            return;
        }
        cx.notify();
        let label = str_field(&host, "label").unwrap_or_default().to_owned();
        let environment = self.environment_label(cx);
        let reply = self.stores.client.call_with_reply("device.testHost", host);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.devices.testing.remove(&id);
                let toast = match result {
                    Ok(_) => Toast::success(t_with("{host}: connection checks passed", &[("host", &label)]))
                        .description(t("Connected or already available locally on each selected environment.")),
                    Err(error) => Toast::error(t_with(
                        "{count, plural, one {{host}: {count} of {total} environments failed} other {{host}: {count} of {total} environments failed}}",
                        &[("host", &label), ("count", "1"), ("total", "1")],
                    ))
                        .error_description(format!("{environment}: {}", crate::model::vcs::error_message(&error))),
                };
                this.stores.show_toast(toast, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Device sources section under the Devices switches.
    pub(super) fn render_device_sources(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let state = self.stream_value(cx);
        let settings = self.settings(cx).clone();
        let active = settings.get("enableDeviceSupport") == Some(&json!(true));
        let supports_eas = state.as_ref().and_then(|s| s.get("supportsEasHosts")) == Some(&json!(true));
        let supports_simlock =
            state.as_ref().and_then(|s| s.get("supportsSimlockHosts")) == Some(&json!(true));
        let simlock_enabled = settings.get("simlockDeviceHostsEnabled") == Some(&json!(true));
        let retry_supported = state.as_ref().and_then(|s| s.get("supportsHostRetry")) == Some(&json!(true));
        let busy = self.devices.busy;
        let disabled = busy || !self.connected(cx);
        let view = cx.entity().downgrade();
        let hosts = |key: &str| settings.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        let mut rows: Vec<AnyElement> = Vec::new();
        let local = state
            .as_ref()
            .and_then(|s| s.get("hosts"))
            .and_then(Value::as_array)
            .and_then(|hosts| hosts.iter().find(|h| str_field(h, "kind") == Some("local")))
            .cloned();
        let local_id = local.as_ref().and_then(|l| str_field(l, "id")).unwrap_or_default().to_owned();
        let local_status = active
            .then(|| host_status(state.as_ref(), &local_id))
            .flatten()
            .map(|mut status| {
                if status.tone == Tone::Error {
                    status.action = Some(("Refresh", json!({})));
                }
                status
            });
        rows.push(self.source_row(
            "local",
            &t("Local simulators"),
            None,
            t("Simulators and emulators installed on this environment's machine."),
            local_status,
            active.then(|| local.as_ref().and_then(|l| l.get("platforms")).and_then(Value::as_array).cloned()).flatten(),
            None,
            cx,
        ));
        for host in hosts("deviceHosts") {
            let id = str_field(&host, "id").unwrap_or_default().to_owned();
            let status = if self.devices.testing.contains(&id) {
                Some(Status { tone: Tone::Pending, label: t("Testing connection"), detail: None, action: None })
            } else {
                active.then(|| host_status(state.as_ref(), &id)).flatten().map(|mut status| {
                    if status.tone == Tone::Error && retry_supported {
                        status.label = t("Can't connect");
                        status.action = Some(("Retry", json!({"retryHostId": id})));
                    }
                    status
                })
            };
            let actions = {
                let (edit_host, test_host, remove_host) = (host.clone(), host.clone(), host.clone());
                let (edit_view, test_view, remove_view) = (view.clone(), view.clone(), view.clone());
                self.row_actions(
                    &format!("ssh-{id}"),
                    disabled,
                    Some(Rc::new(move |window, cx| {
                        let host = edit_host.clone();
                        let _ = edit_view.update(cx, |this, cx| this.open_host_editor(Some(host), window, cx));
                    })),
                    Some(("Test connection", Rc::new(move |_, cx| {
                        let host = test_host.clone();
                        let _ = test_view.update(cx, |this, cx| this.test_ssh_host(host, cx));
                    }))),
                    Rc::new(move |_, cx| {
                        let host = remove_host.clone();
                        let _ = remove_view.update(cx, |this, cx| this.save_ssh_host(host.clone(), host, true, cx));
                    }),
                    cx,
                )
            };
            rows.push(self.source_row(
                &format!("ssh-{id}"),
                str_field(&host, "label").unwrap_or_default(),
                Some("SSH"),
                str_field(&host, "target").unwrap_or_default().to_owned(),
                status,
                active.then(|| host_platforms(state.as_ref(), &id)).flatten(),
                Some(actions),
                cx,
            ));
        }
        if supports_eas {
            for host in hosts("easDeviceHosts") {
                let id = str_field(&host, "id").unwrap_or_default().to_owned();
                let edit: RowAction = {
                    let (view, host) = (view.clone(), host.clone());
                    Rc::new(move |window, cx| {
                        let host = host.clone();
                        let _ = view.update(cx, |this, cx| this.open_eas_editor(Some(host), window, cx));
                    })
                };
                let remove = {
                    let (view, id) = (view.clone(), id.clone());
                    Rc::new(move |_: &mut Window, cx: &mut App| {
                        let id = id.clone();
                        let _ = view.update(cx, |this, cx| {
                            this.remove_listed("easDeviceHosts", id, "Expo host not removed everywhere", cx)
                        });
                    })
                };
                let actions = self.row_actions(&format!("eas-{id}"), disabled, Some(edit), None, remove, cx);
                rows.push(self.source_row(
                    &format!("eas-{id}"),
                    str_field(&host, "label").unwrap_or_default(),
                    Some("Expo"),
                    eas::session_limits(&host),
                    active.then(|| host_status(state.as_ref(), &id)).flatten(),
                    active.then(|| host_platforms(state.as_ref(), &id)).flatten(),
                    Some(actions),
                    cx,
                ));
            }
        }
        if supports_simlock && simlock_enabled {
            for host in hosts("simlockDeviceHosts") {
                let id = str_field(&host, "id").unwrap_or_default().to_owned();
                let gateway = str_field(&host, "gatewayUrl").unwrap_or_default();
                let gateway = gateway
                    .strip_prefix("https://")
                    .or_else(|| gateway.strip_prefix("http://"))
                    .unwrap_or(gateway);
                let edit: RowAction = {
                    let (view, host) = (view.clone(), host.clone());
                    Rc::new(move |window, cx| {
                        let host = host.clone();
                        let _ = view.update(cx, |this, cx| this.open_simlock_editor(Some(host), window, cx));
                    })
                };
                let remove = {
                    let (view, id) = (view.clone(), id.clone());
                    Rc::new(move |_: &mut Window, cx: &mut App| {
                        let id = id.clone();
                        let _ = view.update(cx, |this, cx| {
                            this.remove_simlock_host(id, cx)
                        });
                    })
                };
                let actions = self.row_actions(&format!("simlock-{id}"), disabled, Some(edit), None, remove, cx);
                rows.push(self.source_row(
                    &format!("simlock-{id}"),
                    str_field(&host, "label").unwrap_or_default(),
                    Some("Simlock"),
                    format!("{gateway} · {}", simlock::lease_limits(&host)),
                    active.then(|| host_status(state.as_ref(), &id)).flatten(),
                    active.then(|| host_platforms(state.as_ref(), &id)).flatten(),
                    Some(actions),
                    cx,
                ));
            }
        }
        let add_enabled = !disabled && self.devices.editor.is_none();
        let add_trigger = kit::outline_button("add-device-source", Some(Lucide::Plus), jsx("Add source"), add_enabled, cx)
            .child(lucide(Lucide::ChevronDown).size(px(14.)).text_color(theme.muted_foreground));
        let add_menu: AnyElement = if add_enabled {
            let view = view.clone();
            Popover::new("add-device-source-menu")
                .anchor(Anchor::TopRight)
                .appearance(false)
                .trigger(popup::trigger(add_trigger))
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let item = |id: &'static str, label: String, open: fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>), cx: &App| {
                        let (view, popover) = (view.clone(), popover.clone());
                        popup::item(id, cx).child(label).on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = view.update(cx, |this, cx| open(this, window, cx));
                        })
                    };
                    let ssh = item("add-ssh-host", jsx("Machine over SSH"), |this, window, cx| this.open_host_editor(None, window, cx), cx);
                    let eas = supports_eas.then(|| {
                        item("add-eas-host", jsx("Expo Simulators"), |this, window, cx| this.open_eas_editor(None, window, cx), cx)
                    });
                    let simlock = (supports_simlock && simlock_enabled).then(|| {
                        item("add-simlock-host", jsx("Simlock pool (alpha)"), |this, window, cx| this.open_simlock_editor(None, window, cx), cx)
                    });
                    popup::menu(cx).child(ssh).children(eas).children(simlock)
                })
                .into_any_element()
        } else {
            add_trigger.into_any_element()
        };
        kit::section(t("Device sources"))
            .header_action(add_menu)
            .children(rows)
            .into_any_element()
    }

    fn connected(&self, cx: &App) -> bool {
        self.stores.shell.read(cx).connection == crate::state::Connection::Connected
    }

    /// Edit, and a More menu with `extra` and Remove.
    fn row_actions(
        &self,
        key: &str,
        disabled: bool,
        edit: Option<RowAction>,
        extra: Option<(&'static str, RowAction)>,
        remove: RowAction,
        cx: &App,
    ) -> Div {
        let theme = cx.theme().clone();
        let edit_enabled = !disabled && edit.is_some();
        let edit_button = kit::outline_button(SharedString::from(format!("{key}-edit")), None, jsx("Edit"), edit_enabled, cx)
            .when_some(edit.filter(|_| edit_enabled), |b, edit| {
                b.on_click(move |_, window, cx| edit(window, cx))
            });
        let more = kit::ghost_icon_button(
            SharedString::from(format!("{key}-more")),
            Lucide::EllipsisVertical,
            28.,
            16.,
            cx,
        )
        .tooltip(tip(t("More")));
        let more: AnyElement = if disabled {
            div().opacity(0.64).child(more).into_any_element()
        } else {
            Popover::new(SharedString::from(format!("{key}-menu")))
                .anchor(Anchor::TopRight)
                .appearance(false)
                .trigger(popup::trigger(more))
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let danger = theme.danger;
                    let remove = remove.clone();
                    let remove_popover = popover.clone();
                    popup::menu(cx)
                        .children(extra.clone().map(|(label, run)| {
                            let popover = popover.clone();
                            popup::item("source-extra", cx).child(jsx(label)).on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                run(window, cx);
                            })
                        }))
                        .child(popup::item("source-remove", cx).text_color(danger).child(jsx("Remove")).on_click(
                            move |_, window, cx| {
                                remove_popover.update(cx, |state, cx| state.dismiss(window, cx));
                                remove(window, cx);
                            },
                        ))
                })
                .into_any_element()
        };
        h_flex().flex_none().gap_1().child(edit_button).child(more)
    }

    /// `DeviceSourceRow`.
    #[allow(clippy::too_many_arguments)]
    fn source_row(
        &self,
        key: &str,
        title: &str,
        kind: Option<&str>,
        description: String,
        status: Option<Status>,
        platforms: Option<Vec<Value>>,
        actions: Option<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let problem = status.as_ref().filter(|s| s.tone != Tone::Pending).map(|status| {
            let action = status.action.clone().map(|(label, input)| {
                let stores = self.stores.clone();
                div()
                    .id(SharedString::from(format!("{key}-status-action")))
                    .underline()
                    .cursor_pointer()
                    .child(t(label))
                    .on_click(move |_, _, _| stores.client.call("device.list", input.clone()))
            });
            let details = status.detail.clone().filter(|_| status.tone == Tone::Warning).map(|detail| {
                div()
                    .id(SharedString::from(format!("{key}-status-details")))
                    .underline()
                    .cursor_pointer()
                    .tooltip(tip(detail))
                    .child(t("Details"))
            });
            h_flex()
                .mt_1()
                .flex_wrap()
                .gap_1p5()
                .tw_xs()
                .text_color(if status.tone == Tone::Error {
                    theme.danger
                } else {
                    extra.warning_foreground
                })
                .child(match (&status.detail, status.tone) {
                    (Some(detail), Tone::Error) => detail.clone(),
                    _ => status.label.clone(),
                })
                .children(details)
                .children(action)
        });
        let pending = status.as_ref().filter(|s| s.tone == Tone::Pending).map(|status| {
            h_flex()
                .flex_none()
                .gap_1p5()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(super::providers::layout::spinner(12., cx))
                .child(status.label.clone())
        });
        let platform_icons = pending.is_none().then(|| {
            h_flex().flex_none().gap_0p5().children(
                [("ios", "iOS", "app-icons/Apple.svg"), ("android", "Android", "app-icons/Android.svg")]
                    .into_iter()
                    .filter_map(|(platform, label, icon)| {
                        let entry = platforms
                            .as_ref()?
                            .iter()
                            .find(|p| str_field(p, "platform") == Some(platform))?
                            .clone();
                        let available = entry.get("available").and_then(Value::as_bool) == Some(true);
                        let line = if available {
                            format!("{label} available")
                        } else {
                            format!("{label} not available")
                        };
                        let reason = str_field(&entry, "reason")
                            .map(str::to_owned)
                            .filter(|_| !available)
                            .unwrap_or_else(|| if available { String::new() } else { t("Not set up on this machine.") });
                        let tooltip = if reason.is_empty() { line } else { format!("{line}\n{reason}") };
                        let accent = theme.accent;
                        Some(
                            div()
                                .id(SharedString::from(format!("{key}-{platform}")))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .hover(move |s| s.bg(accent))
                                .tooltip(tip(tooltip))
                                .child(
                                    Icon::empty()
                                        .path(icon)
                                        .size(px(14.))
                                        .when(platform == "ios", |i| i.mt(px(-1.)))
                                        .text_color(if available {
                                            theme.foreground
                                        } else {
                                            theme.muted_foreground.opacity(0.45)
                                        }),
                                ),
                        )
                    }),
            )
        });
        h_flex()
            .id(SharedString::from(format!("source-{key}")))
            .gap_3()
            .px_4()
            .py_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_1p5()
                            .child(
                                div()
                                    .truncate()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(title.to_owned()),
                            )
                            .children(kind.map(|kind| {
                                div()
                                    .flex_none()
                                    .px_1()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_size(px(10.))
                                    .line_height(px(14.))
                                    .text_color(theme.muted_foreground)
                                    .child(kind.to_uppercase())
                            })),
                    )
                    .child(
                        div()
                            .truncate()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(description),
                    )
                    .children(problem),
            )
            .children(pending)
            .children(platform_icons)
            .children(actions)
            .into_any_element()
    }
}

pub enum HostEvent {
    Close,
    Save { host: Value, original: Value },
}

/// `DeviceHostEditor`: a machine over SSH, with a connection check before saving.
pub struct HostEditor {
    stores: Stores,
    pub focus: FocusHandle,
    id: String,
    original: Option<Value>,
    environment: String,
    label: Entity<InputState>,
    target: Entity<InputState>,
    identity: Entity<InputState>,
    port: Entity<InputState>,
    options_open: bool,
    /// The connection key the check ran for, and how it went.
    check: Option<(String, Option<Result<Value, String>>)>,
    show_error: bool,
    busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HostEvent> for HostEditor {}

impl HostEditor {
    fn new(host: Option<Value>, environment: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |key: &str| host.as_ref().and_then(|h| h.get(key));
        let text = |key: &str| {
            field(key)
                .map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string()))
                .unwrap_or_default()
        };
        let input = |value: String, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_owned();
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        let label = input(text("label"), "Mac mini", window, cx);
        let target = input(text("target"), &t("user@host or SSH alias"), window, cx);
        let identity = input(text("identityFile"), &t("SSH config default"), window, cx);
        let port = input(text("port"), &t_ctx("Default", "uses the default SSH port"), window, cx);
        let subscriptions = [&label, &target, &identity, &port]
            .into_iter()
            .map(|state| {
                cx.subscribe_in(state, window, |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    _ => {}
                })
            })
            .collect();
        let focus = label.read(cx).focus_handle(cx);
        Self {
            stores: Stores::get(cx),
            focus,
            id: field("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            options_open: field("port").is_some() || field("identityFile").is_some(),
            original: host,
            environment,
            label,
            target,
            identity,
            port,
            check: None,
            show_error: false,
            busy: false,
            _subscriptions: subscriptions,
        }
    }

    fn values(&self, cx: &App) -> [String; 4] {
        [&self.label, &self.target, &self.identity, &self.port].map(|s| s.read(cx).value().to_string())
    }

    fn draft(&self, cx: &App) -> Option<Value> {
        let [label, target, identity, port] = self.values(cx);
        parse_ssh_host(&self.id, &label, &target, &identity, &port)
    }

    /// `deviceHostConnectionKey`.
    fn connection_key(&self, cx: &App) -> String {
        let [_, target, identity, port] = self.values(cx);
        format!("{}|{}|{}", target.trim(), port.trim(), identity.trim())
    }

    fn checking(&self) -> bool {
        matches!(self.check, Some((_, None)))
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.draft(cx) else {
            return;
        };
        let key = self.connection_key(cx);
        self.check = Some((key.clone(), None));
        self.show_error = false;
        cx.notify();
        let reply = self.stores.client.call_with_reply("device.testHost", host);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Environment disconnected".into()));
            let _ = this.update(cx, |this, cx| {
                if this.check.as_ref().is_some_and(|(at, _)| *at == key) {
                    this.check = Some((key, Some(result.map_err(|e| crate::model::vcs::error_message(&e)))));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let [label, ..] = self.values(cx);
        if self.busy || self.checking() || label.trim().is_empty() {
            return;
        }
        if let Some(host) = self.draft(cx) {
            self.busy = true;
            let original = self.original.clone().unwrap_or_else(|| host.clone());
            cx.emit(HostEvent::Save { host, original });
            cx.notify();
        }
    }
}

impl Render for HostEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let key = self.connection_key(cx);
        let result = match &self.check {
            Some((at, result)) if *at == key => Some(result.clone()),
            _ => None,
        };
        let checking = matches!(result, Some(None));
        let valid = self.draft(cx).is_some();
        let [label, ..] = self.values(cx);
        let summary = match &result {
            Some(None) => t("Checking environments…"),
            Some(Some(Err(_))) => t_with("{failed} of {total} failed", &[("failed", "1"), ("total", "1")]),
            Some(Some(Ok(_))) => t("Connection checks passed"),
            None => t("Check access before saving"),
        };
        let test_enabled = !self.busy && !checking && valid;
        let test_button = kit::outline_button("device-host-test", None, jsx("Test connection"), test_enabled, cx)
            .when(checking, |b| b.child(super::providers::layout::spinner(12., cx)))
            .when(test_enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.test(cx))));
        let result_row = result.clone().flatten().map(|result| {
            let (icon, text, color): (Option<Lucide>, String, Hsla) = match &result {
                Ok(summary) if str_field(summary, "kind") == Some("local") => {
                    (Some(Lucide::Monitor), jsx("Already available locally"), theme.muted_foreground)
                }
                Ok(_) => (Some(Lucide::Check), jsx("Connected"), theme.muted_foreground),
                Err(_) => (Some(Lucide::X), t_ctx("Failed", "connection check status"), theme.danger),
            };
            let platforms: Vec<Value> = result
                .as_ref()
                .ok()
                .filter(|s| str_field(s, "kind") != Some("local"))
                .and_then(|s| s.get("platforms"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            v_flex()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .px_3()
                .py_2p5()
                .tw_xs()
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(self.environment.clone()))
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_1p5()
                                .text_color(color)
                                .children(icon.map(|i| lucide(i).size(px(12.))))
                                .child(text),
                        ),
                )
                .when(!platforms.is_empty(), |d| {
                    d.child(h_flex().mt_1p5().flex_wrap().gap_x_4().gap_y_1().text_color(theme.muted_foreground).children(
                        platforms.iter().map(|p| {
                            let name = if str_field(p, "platform") == Some("ios") { "iOS" } else { "Android" };
                            let available = p.get("available").and_then(Value::as_bool) == Some(true);
                            h_flex()
                                .gap_1()
                                .child(lucide(if available { Lucide::Check } else { Lucide::Minus }).size(px(12.)))
                                .child(if available {
                                    format!("{name} available")
                                } else {
                                    format!("{name} unavailable")
                                })
                        }),
                    ))
                })
                .when_some(result.as_ref().err().cloned(), |d, error| {
                    let open = self.show_error;
                    d.child(
                        v_flex()
                            .mt_1p5()
                            .text_color(theme.muted_foreground)
                            .child(
                                div()
                                    .id("device-host-show-error")
                                    .cursor_pointer()
                                    .child(format!("{} {}", if open { "▾" } else { "▸" }, jsx("Show error")))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_error = !this.show_error;
                                        cx.notify();
                                    })),
                            )
                            .when(open, |d| {
                                d.child(div().id("device-host-error").mt_1().max_h(px(128.)).overflow_y_scroll().child(error))
                            }),
                    )
                })
        });
        let options_open = self.options_open;
        let save_enabled = !self.busy && !checking && valid && !label.trim().is_empty();
        let close = cx.listener(|this, _, _, cx| {
            if !this.busy {
                cx.emit(HostEvent::Close);
            }
        });
        dialog::overlay("device-host-editor", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !this.busy {
                    cx.emit(HostEvent::Close);
                }
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, _, cx| {
                cx.stop_propagation();
                if !this.busy {
                    cx.emit(HostEvent::Close);
                }
            }))
            .on_click(close)
            .child(
                dialog::popup("device-host-editor-popup", 512., cx)
                    .child(
                        dialog::header(
                            t(if self.original.is_none() { "Add device host" } else { "Edit device host" }),
                            Some(
                                format!(
                                    "{} {}",
                                    t_with("Connect from {environment}.", &[("environment", &self.environment)]),
                                    jsx("Hosts on the same machine are skipped.")
                                )
                                .into(),
                            ),
                            cx,
                        )
                        .pb_3(),
                    )
                    .child(
                        v_flex()
                            .px_6()
                            .pt_1()
                            .pb_6()
                            .gap_4()
                            .child(form::field(t("Name"), None, form::input(&self.label, cx), cx))
                            .child(form::field(jsx("SSH target"), None, form::input(&self.target, cx), cx))
                            .child(
                                v_flex()
                                    .tw_sm()
                                    .child(
                                        div()
                                            .id("device-host-options")
                                            .cursor_pointer()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("{} {}", if options_open { "▾" } else { "▸" }, jsx("SSH options")))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.options_open = !this.options_open;
                                                cx.notify();
                                            })),
                                    )
                                    .when(options_open, |d| {
                                        d.child(
                                            h_flex()
                                                .mt_3()
                                                .gap_3()
                                                .child(div().flex_1().min_w_0().child(form::field(
                                                    jsx("Identity file"),
                                                    None,
                                                    form::input(&self.identity, cx),
                                                    cx,
                                                )))
                                                .child(div().w(px(112.)).flex_none().child(form::field(
                                                    jsx("Port"),
                                                    None,
                                                    form::input(&self.port, cx),
                                                    cx,
                                                ))),
                                        )
                                        .child(div().mt_2().child(form::note(
                                            jsx("Optional. Resolved separately on each environment."),
                                            cx,
                                        )))
                                    }),
                            )
                            .child(
                                v_flex()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(theme.border.opacity(0.6))
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .gap_3()
                                            .px_3()
                                            .py_2p5()
                                            .child(form::note(summary, cx))
                                            .child(test_button),
                                    )
                                    .children(result_row),
                            ),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button_with("device-host-cancel", None, t("Cancel"), Variant::Ghost, !self.busy, cx)
                                    .when(!self.busy, |b| {
                                        b.on_click(cx.listener(|_, _, _, cx| cx.emit(HostEvent::Close)))
                                    }),
                            )
                            .child(
                                dialog::button_with("device-host-save", None, jsx("Save host"), Variant::Primary, save_enabled, cx)
                                    .when(self.busy, |b| b.child(super::providers::layout::spinner(12., cx)))
                                    .when(save_enabled, |b| {
                                        b.on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                                    }),
                            ),
                    )
                    .when(!self.busy, |d| {
                        d.child(
                            dialog::close_button("device-host-close", cx)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(HostEvent::Close))),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_ssh_host, update_device_hosts};
    use serde_json::json;

    #[test]
    fn ssh_drafts_parse_as_the_server_schema_does() {
        assert_eq!(
            parse_ssh_host("h1", "", " mac@studio ", " ~/.ssh/id ", "2222"),
            Some(json!({"kind": "ssh", "id": "h1", "label": "mac@studio", "target": "mac@studio", "identityFile": "~/.ssh/id", "port": 2222}))
        );
        assert_eq!(parse_ssh_host("h1", "Mac", "-oProxy", "", ""), None);
        assert_eq!(parse_ssh_host("h1", "Mac", "a b", "", ""), None);
        assert_eq!(parse_ssh_host("h1", "Mac", "mac", "", "70000"), None);
    }

    #[test]
    fn hosts_update_by_id_then_by_destination() {
        let a = json!({"kind": "ssh", "id": "a", "label": "A", "target": "a.local"});
        let b = json!({"kind": "ssh", "id": "b", "label": "B", "target": "b.local"});
        let hosts = vec![a.clone(), b.clone()];
        let renamed = json!({"kind": "ssh", "id": "a", "label": "Renamed", "target": "a.local"});
        assert_eq!(update_device_hosts(&hosts, &renamed, false, &a).unwrap()[0]["label"], "Renamed");
        let same_place = json!({"kind": "ssh", "id": "new", "label": "B2", "target": "b.local"});
        let updated = update_device_hosts(&hosts, &same_place, false, &same_place).unwrap();
        assert_eq!(updated.len(), 2);
        assert_eq!(updated[1]["id"], "b");
        assert_eq!(update_device_hosts(&hosts, &a, true, &a).unwrap(), vec![b.clone()]);
        let fresh = json!({"kind": "ssh", "id": "c", "label": "C", "target": "c.local"});
        assert_eq!(update_device_hosts(&hosts, &fresh, false, &fresh).unwrap().len(), 3);
        let twice = vec![a.clone(), json!({"kind": "ssh", "id": "d", "label": "D", "target": "a.local"})];
        assert!(update_device_hosts(&twice, &fresh, false, &json!({"id": "zz", "target": "a.local"})).is_err());
    }
}
