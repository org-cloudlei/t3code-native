//! `ProviderSetupSection.tsx`: Antigravity's setup — where it runs, its managed runtime, and
//! its sign-in.

use super::auth::{AuthSection, Watch, failure_text, live_provider, watch};
use crate::i18n::t_jsx;
use super::jsx::confirm_answers;
use crate::i18n::{t, t_with};
use super::drivers;
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::state::Stores;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, tip};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

pub struct AntigravitySetup {
    instance_id: String,
    stores: Stores,
    auth: Watch,
    install: Watch,
    account: Entity<AuthSection>,
    pending: Option<&'static str>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

/// Bytes as the web's one-decimal megabytes.
fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_000_000.)
}

impl AntigravitySetup {
    pub fn new(instance_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let (auth, mut subscriptions) =
            watch("provider.auth.subscribe", &instance_id, |this: &mut Self| &mut this.auth, cx);
        let (install, more) = watch(
            "provider.install.subscribe",
            &instance_id,
            |this: &mut Self| &mut this.install,
            cx,
        );
        subscriptions.extend(more);
        subscriptions.push(cx.observe(&stores.config, |_, _, cx| cx.notify()));
        let account = cx.new(|cx| AuthSection::new(instance_id.clone(), false, window, cx));
        Self {
            instance_id,
            stores,
            auth,
            install,
            account,
            pending: None,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    /// `runCommand`: one command at a time, its label read out while it runs.
    fn run(&mut self, label: &'static str, tag: &'static str, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(label);
        self.error = None;
        let mut payload = json!({"instanceId": self.instance_id});
        if tag == "provider.install.cancel" {
            payload["operationId"] = self
                .install
                .value
                .as_ref()
                .and_then(|i| i.get("operationId"))
                .cloned()
                .unwrap_or(Value::Null);
        }
        let reply = self.stores.client.call_with_reply(tag, payload);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => this.error = Some(failure_text(&error, &t("Provider setup failed."))),
                    Err(_) => this.error = Some(t("Provider setup failed. Try again.")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn instance(&self, cx: &App) -> Value {
        self.stores
            .config
            .read(cx)
            .config
            .settings
            .pointer(&format!("/providerInstances/{}", self.instance_id))
            .cloned()
            .unwrap_or_else(|| json!({"driver": "antigravity"}))
    }

    /// `onEnable`: the instance switched on.
    fn enable(&mut self, cx: &mut Context<Self>) {
        let mut next = self.instance(cx);
        next["enabled"] = json!(true);
        let reply = self.stores.client.call_with_reply(
            "server.updateSettings",
            json!({"patch": {}, "providerInstanceMutation": {"operation": "upsert", "instanceId": self.instance_id, "instance": next}}),
        );
        let stores = self.stores.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Err(error)) = reply.recv().await {
                cx.update(|cx| {
                    stores.show_toast(Toast::error(t("Could not update provider instance")).error_description(error), cx)
                });
            }
        })
        .detach();
    }

    fn remove_runtime(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let environment = self.stores.config.read(cx).config.environment_label();
        let answer = window.prompt(
            PromptLevel::Warning,
            &t_with(
                "Remove the downloaded Antigravity runtime from {environment}? Google sign-in and thread history are kept.",
                &[("environment", &environment)],
            ),
            None,
            &confirm_answers(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.run("Removing runtime", "provider.install.remove", cx));
            }
        })
        .detach();
    }
}

impl Render for AntigravitySetup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let divider = theme.border.opacity(0.5);
        let environment = self.stores.config.read(cx).config.environment_label();
        let instance = self.instance(cx);
        let enabled = drivers::instance_enabled(&instance);
        let binary_path = drivers::config_string(instance.get("config"), "binaryPath").map(str::to_owned);
        let provider = live_provider(&self.stores, &self.instance_id, cx);
        let id = self.instance_id.clone();
        let mut rows: Vec<AnyElement> = vec![
            kit::row(format!("{id}-setup-environment"), t("Environment"))
                .desc(t("Device that runs this provider."))
                .control(
                    v_flex()
                        .min_w_0()
                        .gap_2()
                        .items_end()
                        .tw_xs()
                        .child(div().text_color(theme.muted_foreground).child(environment))
                        .when(!enabled, |d| {
                            d.child(
                                kit::outline_button(
                                    SharedString::from(format!("{id}-enable")),
                                    None,
                                    t_jsx("Enable Antigravity"),
                                    true,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.enable(cx))),
                            )
                        }),
                )
                .into_any_element(),
        ];
        match provider.as_ref().filter(|p| p.get("setup").is_some_and(|s| s.is_object())) {
            None => rows.push(
                kit::row(format!("{id}-update-required"), t("Update required"))
                    .desc(t("Update this environment to manage Antigravity."))
                    .into_any_element(),
            ),
            Some(provider) => {
                let auth = self.auth.value.as_ref();
                let installation = self.install.value.as_ref();
                let phase = auth.and_then(|a| str_field(a, "phase")).unwrap_or_default();
                let auth_active = matches!(phase, "starting" | "waiting" | "verifying");
                let install_phase = installation.and_then(|i| str_field(i, "phase")).unwrap_or_default();
                let install_active = matches!(install_phase, "downloading" | "extracting" | "verifying");
                let custom_binary = binary_path.is_some();
                let installed_version = installation.and_then(|i| str_field(i, "installedVersion"));
                let installed = provider.get("installed").and_then(Value::as_bool) != Some(false)
                    || (!custom_binary && installed_version.is_some());
                let can_install = provider.pointer("/setup/canInstall").and_then(Value::as_bool) == Some(true);
                let disabled = self.pending.is_some();
                let total = installation.and_then(|i| i.get("totalBytes")).and_then(Value::as_u64);
                let downloaded = installation
                    .and_then(|i| i.get("downloadedBytes"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let status_message = match (installation, install_phase) {
                    (None, _) => t("Checking the Antigravity runtime."),
                    (_, "downloading") => match total {
                        None => t_with("Downloading {downloaded} MB.", &[("downloaded", &megabytes(downloaded))]),
                        Some(total) => t_with(
                            "Downloading {downloaded} MB of {total} MB.",
                            &[("downloaded", &megabytes(downloaded)), ("total", &megabytes(total))],
                        ),
                    },
                    (_, "extracting") => t("Extracting Antigravity."),
                    (_, "verifying") => t("Checking the downloaded runtime."),
                    _ if installed => t("Installed."),
                    _ if custom_binary => {
                        if enabled {
                            t("The configured Antigravity runtime is unavailable.")
                        } else {
                            t("The configured Antigravity runtime has not been checked.")
                        }
                    }
                    _ => match total.filter(|t| *t > 0) {
                        Some(total) => t_with(
                            "{size} MB download.",
                            &[("size", &crate::i18n::number(total.div_ceil(1_000_000)))],
                        ),
                        None => t("Not installed."),
                    },
                };
                let install_message = installation
                    .and_then(|i| str_field(i, "message"))
                    .filter(|m| !install_active && *m != status_message)
                    .map(str::to_owned);
                let action: Option<AnyElement> = if install_active
                    && installation.and_then(|i| str_field(i, "operationId")).is_some()
                {
                    Some(
                        kit::outline_button(SharedString::from(format!("{id}-install-cancel")), None, t_jsx("Cancel installation"), !disabled, cx)
                            .w_full()
                            .justify_center()
                            .when(!disabled, |b| {
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.run("Cancelling installation", "provider.install.cancel", cx)
                                }))
                            })
                            .into_any_element(),
                    )
                } else if !install_active && can_install {
                    let version = installation.and_then(|i| str_field(i, "version"));
                    let label = if installed_version.is_some() {
                        if version.is_some() && version != installed_version {
                            t("Update Antigravity")
                        } else {
                            t("Reinstall Antigravity")
                        }
                    } else if matches!(install_phase, "failed" | "cancelled") {
                        t("Retry installation")
                    } else if installed {
                        t("Install managed runtime")
                    } else {
                        t("Install Antigravity")
                    };
                    let enabled = !disabled && !auth_active;
                    Some(
                        kit::outline_button(SharedString::from(format!("{id}-install")), None, label, enabled, cx)
                            .w_full()
                            .justify_center()
                            .when(enabled, |b| {
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.run("Starting installation", "provider.install.start", cx)
                                }))
                            })
                            .into_any_element(),
                    )
                } else {
                    None
                };
                let can_remove = installation.and_then(|i| i.get("canRemove")).and_then(Value::as_bool) == Some(true)
                    && !install_active;
                let remove = can_remove.then(|| {
                    let enabled = !disabled && !auth_active;
                    let accent = theme.accent;
                    div()
                        .id(SharedString::from(format!("{id}-remove-runtime")))
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .text_color(theme.muted_foreground)
                        .tooltip(tip(t_jsx("Remove downloaded runtime")))
                        .child(super::layout::trash_2().size(px(14.)))
                        .when(!enabled, |d| d.opacity(0.64))
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(accent))
                                .on_click(cx.listener(|this, _, window, cx| this.remove_runtime(window, cx)))
                        })
                });
                let progress = (install_phase == "downloading").then_some(total).flatten().filter(|t| *t > 0).map(|total| {
                    let fraction = (downloaded as f32 / total as f32).clamp(0., 1.);
                    div()
                        .h(px(4.))
                        .w_full()
                        .rounded_full()
                        .bg(theme.muted)
                        .overflow_hidden()
                        .child(div().h_full().w(relative(fraction)).rounded_full().bg(theme.primary))
                });
                let mut notes = v_flex().gap_2();
                if custom_binary {
                    notes = notes.child(t_jsx("Uses the custom binary path below. Installation keeps that path."));
                }
                if !installed && !can_install {
                    notes = notes.child(t_jsx(
                        "Automatic installation unavailable. Set a binary path or use another environment.",
                    ));
                }
                let mut runtime = kit::row(format!("{id}-runtime"), t("Runtime"))
                    .desc(t("Install and manage Antigravity."))
                    .control(
                        v_flex()
                            .w(px(224.))
                            .min_w_0()
                            .gap_2()
                            .items_end()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(div().min_h(px(16.)).child(status_message))
                            .child(div().h(px(4.)).w_full().children(progress))
                            .children(install_message.map(|m| div().text_right().child(m)))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_h(px(28.))
                                    .gap_2()
                                    .child(div().w(px(28.)).flex_none().children(remove))
                                    .child(div().flex_1().min_w_0().children(action)),
                            ),
                    );
                if custom_binary || (!installed && !can_install) {
                    runtime = runtime.status(notes);
                }
                rows.push(runtime.into_any_element());
                rows.push(self.account.clone().into_any_element());
                if let Some(error) = &self.error {
                    rows.push(
                        div()
                            .px_4()
                            .py_3()
                            .tw_xs()
                            .text_color(theme.danger)
                            .child(error.clone())
                            .into_any_element(),
                    );
                }
            }
        }
        v_flex().tw_xs().children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .when(index > 0, |d| d.border_t_1().border_color(divider))
                .child(row)
        }))
    }
}
