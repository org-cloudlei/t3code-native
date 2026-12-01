//! `TelemetryExportSettings.tsx`: the OTLP traces, metrics and logs endpoints of one
//! environment, each with a reachability test, saved together.

use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::kit;
use crate::ui::settings::panes::{machine_icon, sm_outline};
use crate::ui::settings::SettingsView;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::i18n::{t, t_ctx, t_parts, t_with};
use crate::i18n::t_jsx;
use serde_json::{Value, json};

/// `SIGNALS`: the setting, where the running value came from, its variable, label and signal.
const SIGNALS: [(&str, &str, &str, &str, &str); 3] = [
    (
        "otlpTracesUrl",
        "otlpTracesSource",
        "otlpTracesVariable",
        "Traces endpoint",
        "traces",
    ),
    (
        "otlpMetricsUrl",
        "otlpMetricsSource",
        "otlpMetricsVariable",
        "Metrics endpoint",
        "metrics",
    ),
    (
        "otlpLogsUrl",
        "otlpLogsSource",
        "otlpLogsVariable",
        "Logs endpoint",
        "logs",
    ),
];

/// A signal's label in the UI language (`SIGNALS`).
fn signal_label(label: &str) -> String {
    match label {
        "Traces endpoint" => t("Traces endpoint"),
        "Metrics endpoint" => t("Metrics endpoint"),
        "Logs endpoint" => t("Logs endpoint"),
        _ => label.to_owned(),
    }
}

/// One endpoint test: the URL it tested and, once it answered, the result.
#[derive(Clone, PartialEq)]
struct Check {
    url: String,
    result: Option<Value>,
    seq: u64,
}

pub(in crate::ui::settings) struct ExportState {
    pub inputs: [Entity<InputState>; 3],
    /// Edited values that differ from the saved ones.
    drafts: [Option<String>; 3],
    checks: [Option<Check>; 3],
    checks_seeded: bool,
    saving: bool,
    message: Option<&'static str>,
    /// Set while the fields are filled from the saved values, so the fill is not a draft.
    filling: bool,
    seq: u64,
    _subscriptions: Vec<Subscription>,
}

fn is_http(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("http://") && lower.len() > 7) || (lower.starts_with("https://") && lower.len() > 8)
}

impl ExportState {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let inputs = SIGNALS.map(|(_, _, _, _, signal)| {
            cx.new(|cx| {
                InputState::new(window, cx).placeholder(format!("http://localhost:4318/v1/{signal}"))
            })
        });
        let subscriptions = inputs
            .iter()
            .enumerate()
            .map(|(index, input)| {
                cx.subscribe(input, move |this, state, event: &InputEvent, cx| {
                    if let InputEvent::Change = event {
                        let value = state.read(cx).value().to_string();
                        let saved = this.otlp_saved(index, cx);
                        let export = &mut this.panes.diagnostics.export;
                        if export.filling {
                            return;
                        }
                        // Clear restored drafts so a later save cannot overwrite another
                        // client's changes.
                        export.drafts[index] = (value.trim() != saved).then_some(value);
                        export.message = None;
                        cx.notify();
                    }
                })
            })
            .collect();
        Self {
            inputs,
            drafts: [None, None, None],
            checks: [None, None, None],
            checks_seeded: false,
            saving: false,
            message: None,
            filling: false,
            seq: 0,
            _subscriptions: subscriptions,
        }
    }

    /// The page opened: endpoints already set are tested again once the form can.
    pub fn load(&mut self, _stores: &Stores, _cx: &mut Context<SettingsView>) {
        self.checks_seeded = false;
    }
}

impl SettingsView {
    fn otlp_saved(&self, index: usize, cx: &App) -> String {
        self.settings(cx)
            .pointer(&format!("/observability/{}", SIGNALS[index].0))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    fn otlp_running(&self, cx: &App) -> Value {
        self.stores
            .config
            .read(cx)
            .config
            .raw
            .get("observability")
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// `runningOverride`: an environment variable or the desktop bootstrap set the endpoint.
    fn otlp_override(&self, index: usize, cx: &App) -> Option<(String, String, Option<String>)> {
        let (key, source, variable, ..) = SIGNALS[index];
        let running = self.otlp_running(cx);
        let url = running.get(key).and_then(Value::as_str)?;
        let label = match running.get(source).and_then(Value::as_str) {
            Some("environment") => t("Set by environment"),
            Some("bootstrap") => t("Set by desktop"),
            _ => return None,
        };
        Some((
            url.to_owned(),
            label,
            running
                .get(variable)
                .and_then(Value::as_str)
                .map(str::to_owned),
        ))
    }

    fn otlp_value(&self, index: usize, cx: &App) -> String {
        self.panes.diagnostics.export.drafts[index]
            .clone()
            .unwrap_or_else(|| self.otlp_saved(index, cx))
    }

    fn otlp_can_edit(&self) -> bool {
        self.panes.access.can("settings:write")
    }

    fn otlp_can_check(&self, cx: &App) -> bool {
        self.otlp_can_edit()
            && self
                .stores
                .config
                .read(cx)
                .config
                .raw
                .pointer("/environment/capabilities/otlpEndpointCheck")
                == Some(&json!(true))
    }

    fn check_endpoint(&mut self, index: usize, url: String, cx: &mut Context<Self>) {
        if !is_http(&url) {
            return;
        }
        let export = &mut self.panes.diagnostics.export;
        export.seq += 1;
        let seq = export.seq;
        export.checks[index] = Some(Check {
            url: url.clone(),
            result: None,
            seq,
        });
        let reply = self.stores.client.call_with_reply(
            "server.checkOtlpEndpoint",
            json!({"signal": SIGNALS[index].4, "url": url}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err(String::new()));
            let _ = this.update(cx, |this, cx| {
                let checks = &mut this.panes.diagnostics.export.checks;
                if checks[index].as_ref().map(|c| c.seq) != Some(seq) {
                    return;
                }
                match result {
                    Ok(result) => {
                        if let Some(check) = &mut checks[index] {
                            check.result = Some(result);
                        }
                    }
                    Err(_) => checks[index] = None,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The tests the form starts with, for endpoints that are already set.
    fn seed_otlp_checks(&mut self, cx: &mut Context<Self>) {
        if self.panes.diagnostics.export.checks_seeded || !self.otlp_can_check(cx) {
            return;
        }
        self.panes.diagnostics.export.checks_seeded = true;
        for index in 0..SIGNALS.len() {
            let url = self
                .otlp_override(index, cx)
                .map(|(url, ..)| url)
                .unwrap_or_else(|| self.otlp_saved(index, cx));
            if is_http(&url) {
                self.check_endpoint(index, url, cx);
            }
        }
    }

    fn save_otlp(&mut self, cx: &mut Context<Self>) {
        let export = &self.panes.diagnostics.export;
        if export.saving || !self.otlp_can_edit() {
            return;
        }
        let changed: serde_json::Map<String, Value> = (0..SIGNALS.len())
            .filter_map(|index| {
                let value = self.otlp_value(index, cx);
                (value.trim() != self.otlp_saved(index, cx))
                    .then(|| (SIGNALS[index].0.to_owned(), json!(value)))
            })
            .collect();
        if changed.is_empty() {
            return;
        }
        let export = &mut self.panes.diagnostics.export;
        export.saving = true;
        export.message = None;
        let reply = self.stores.client.call_with_reply(
            "server.updateSettings",
            json!({"patch": {"observability": changed}}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err(t("Not connected")));
            let _ = this.update(cx, |this, cx| {
                let export = &mut this.panes.diagnostics.export;
                export.saving = false;
                match result {
                    Ok(_) => {
                        export.drafts = [None, None, None];
                        export.message = Some("Saved. Restart the server to apply.");
                    }
                    // `reportFailure: true`: the command's failure becomes a toast.
                    Err(error) => this.stores.notify_error(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn discard_otlp(&mut self, cx: &mut Context<Self>) {
        let export = &mut self.panes.diagnostics.export;
        export.drafts = [None, None, None];
        export.message = None;
        if !self.otlp_can_check(cx) {
            cx.notify();
            return;
        }
        for index in 0..SIGNALS.len() {
            if self.otlp_override(index, cx).is_some() {
                continue;
            }
            let saved = self.otlp_saved(index, cx);
            let tested = self.panes.diagnostics.export.checks[index]
                .as_ref()
                .map(|c| c.url.clone());
            if tested.as_deref() != Some(saved.as_str()) {
                self.check_endpoint(index, saved, cx);
            }
        }
        cx.notify();
    }

    /// Fields without a draft show the saved value, which may change from another client.
    fn fill_otlp_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for index in 0..SIGNALS.len() {
            if self.panes.diagnostics.export.drafts[index].is_some() {
                continue;
            }
            let saved = self.otlp_saved(index, cx);
            let input = self.panes.diagnostics.export.inputs[index].clone();
            if input.read(cx).value().as_ref() != saved {
                self.panes.diagnostics.export.filling = true;
                input.update(cx, |state, cx| state.set_value(saved, window, cx));
                self.panes.diagnostics.export.filling = false;
            }
        }
    }

    pub(in crate::ui::settings) fn render_telemetry_export(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let state = &self.panes.diagnostics;
        let ready = !(state.trace.pending && state.trace.data.is_none()
            || state.processes.pending && state.processes.data.is_none()
            || state.history.pending && state.history.data.is_none());
        if !ready {
            return div().into_any_element();
        }
        if !self.on_environment {
            return kit::section(t("OpenTelemetry export"))
                .child(self.render_environment_notice(
                    t("Choose one environment to configure its telemetry exports."),
                    cx,
                ))
                .into_any_element();
        }
        self.seed_otlp_checks(cx);
        self.fill_otlp_inputs(window, cx);
        let can_edit = self.otlp_can_edit();
        let can_check = self.otlp_can_check(cx);
        let export = &self.panes.diagnostics.export;
        let saving = export.saving;
        let muted = theme.muted_foreground;
        let mono = theme.mono_font_family.clone();
        let mut form = v_flex().gap_4().px_5().py_4().child(
            div()
                .tw_xs()
                .text_color(muted)
                .child(t_jsx("Send traces, metrics, and logs to an OTLP HTTP receiver. Restart the server to apply. Environment variables override these settings.")),
        );
        if !can_edit {
            form = form.child(div().tw_xs().text_color(muted).child(t_with(
                "This connection lacks permission to change settings on {environment}.",
                &[("environment", &self.environment_label(cx))],
            )));
        }
        let running = self.otlp_running(cx);
        for (index, (key, _, _, label, _)) in SIGNALS.iter().enumerate() {
            let over = self.otlp_override(index, cx);
            let url = over
                .as_ref()
                .map(|(url, ..)| url.clone())
                .unwrap_or_else(|| self.otlp_value(index, cx).trim().to_owned());
            let check = export.checks[index].as_ref();
            let tested = can_check.then(|| endpoint_status(&url, check, cx));
            let status = match (&over, tested) {
                (Some((_, label, _)), Some((check, dot))) => Some((format!("{label} · {check}"), dot)),
                (Some((_, label, _)), None) => Some((label.clone(), muted.opacity(0.4))),
                (None, tested) => tested,
            };
            let checking = check.is_some_and(|c| c.url == url && c.result.is_none());
            let test = can_check.then(|| {
                let enabled = is_http(&url) && !checking;
                let target = url.clone();
                sm_outline(SharedString::from(format!("otlp-test-{index}")), t_jsx("Test"), enabled, cx)
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.check_endpoint(index, target.clone(), cx)
                        }))
                    })
            });
            let running_url = running.get(*key).and_then(Value::as_str).unwrap_or_default();
            let saved = self.otlp_saved(index, cx);
            let note = (saved != running_url || over.as_ref().is_some_and(|o| o.2.is_some()))
                .then(|| {
                    let variable = over.as_ref().and_then(|o| o.2.clone());
                    let base = div().tw_xs().text_color(muted).whitespace_normal();
                    match variable {
                        Some(variable) => {
                            let key = if running_url.is_empty() {
                                "Running: Disabled from <code>{2}</code>"
                            } else {
                                "Running: {1} from <code>{3}</code>"
                            };
                            h_flex()
                                .flex_wrap()
                                .tw_xs()
                                .text_color(muted)
                                .children(t_parts(key).into_iter().map(|part| match part {
                                    crate::i18n::Rich::Text(text) => div().child(text.replace(' ', "\u{a0}")),
                                    crate::i18n::Rich::Value(_) => div().child(running_url.to_owned()),
                                    _ => div().font_family(mono.clone()).child(variable.clone()),
                                }))
                                .into_any_element()
                        }
                        None => base
                            .child(if running_url.is_empty() {
                                t("Running: Disabled")
                            } else {
                                t_with("Running: {url}", &[("url", running_url)])
                            })
                            .into_any_element(),
                    }
                });
            let input = self.panes.diagnostics.export.inputs[index].clone();
            form = form.child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_3()
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .children(status.as_ref().map(|(_, dot)| {
                                        div()
                                            .size(px(12.))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(div().size(px(8.)).rounded_full().bg(*dot))
                                    }))
                                    .child(
                                        div()
                                            .tw(14., 16.)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(signal_label(label)),
                                    ),
                            )
                            .children(status.map(|(label, _)| {
                                div().tw_xs().text_color(muted).child(label)
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(small_input(&input, !saving && can_edit, cx))
                            .children(test),
                    )
                    .children(note),
            );
        }
        let changed = (0..SIGNALS.len())
            .any(|index| self.otlp_value(index, cx).trim() != self.otlp_saved(index, cx));
        let export = &self.panes.diagnostics.export;
        let enabled = changed && !saving && can_edit;
        let footer = h_flex()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .tw_xs()
                    .text_color(muted)
                    .children(export.message.map(|_| t("Saved. Restart the server to apply."))),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        super::super::panes::xs_button(
                            "otlp-discard",
                            None,
                            t_jsx("Discard"),
                            Variant::Outline,
                            enabled,
                            cx,
                        )
                        .when(enabled, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.discard_otlp(cx)))
                        }),
                    )
                    .child(
                        super::super::panes::xs_button(
                            "otlp-save",
                            None,
                            if saving { t("Saving…") } else { t("Save") },
                            Variant::Primary,
                            enabled,
                            cx,
                        )
                        .when(enabled, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.save_otlp(cx)))
                        }),
                    ),
            );
        kit::section(t("OpenTelemetry export"))
            .child(form.child(footer))
            .into_any_element()
    }

    /// `SettingsScopeNotice target="environment"` as its own page, which the web renders inside
    /// the section's card: the scope sentence, the reason, and a row per environment.
    pub(in crate::ui::settings) fn render_environment_notice(
        &self,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let config = &self.stores.config.read(cx).config;
        let kind = config
            .settings
            .get("environmentIcon")
            .and_then(Value::as_str)
            .or_else(|| {
                config
                    .raw
                    .pointer("/environment/platform/machine")
                    .and_then(Value::as_str)
            })
            .unwrap_or("server")
            .to_owned();
        let address = crate::backend::http_base()
            .and_then(|base| url::Url::parse(&base).ok())
            .and_then(|url| {
                url.host_str()
                    .map(|host| match url.port() {
                        Some(port) => format!("{host}:{port}"),
                        None => host.to_owned(),
                    })
            })
            .unwrap_or_else(|| "local".into());
        let accent = theme.accent.opacity(0.5);
        let row = h_flex()
            .id("scope-notice-environment")
            .w_full()
            .min_w_0()
            .px_4()
            .py_3()
            .gap_3()
            .rounded(px(11.))
            .cursor_pointer()
            .hover(move |s| s.bg(accent))
            .child(
                machine_icon(&kind)
                    .size(px(16.))
                    .flex_none()
                    .text_color(theme.muted_foreground),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .truncate()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.environment_label(cx)),
                    )
                    .child(
                        div()
                            .truncate()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(address),
                    ),
            )
            .child(
                lucide(Lucide::ChevronRight)
                    .size(px(16.))
                    .flex_none()
                    .text_color(theme.muted_foreground),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.on_environment = true;
                cx.notify();
            }));
        let scope = self.scope_sentence(cx);
        div()
            .w_full()
            .px_6()
            .pt_6()
            .pb_12()
            .child(
                v_flex()
                    .gap_8()
                    .child(scope)
                    .child(
                        v_flex()
                            .gap_3()
                            .child(
                                div()
                                    .px_4()
                                    .tw_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(message.into()),
                            )
                            .child(kit::group(vec![row.into_any_element()], cx)),
                    ),
            )
            .into_any_element()
    }
}

/// `endpointStatus`: what the last test of `url` found, and its dot.
fn endpoint_status(url: &str, check: Option<&Check>, cx: &App) -> (String, Hsla) {
    let theme = cx.theme();
    let idle = theme.muted_foreground.opacity(0.4);
    if url.is_empty() {
        return (t_ctx("Off", "export disabled"), idle);
    }
    let Some(check) = check.filter(|c| c.url == url) else {
        return (t("Not checked"), idle);
    };
    let Some(result) = &check.result else {
        return (t("Checking…"), crate::theme::extra(cx).warning);
    };
    match result.get("_tag").and_then(Value::as_str) {
        Some("Accepted") => (
            t_with(
                "Connected · {ms} ms",
                &[(
                    "ms",
                    &crate::i18n::number(result.get("latencyMs").and_then(Value::as_f64).unwrap_or(0.).round()),
                )],
            ),
            super::success(),
        ),
        Some("Rejected") => (
            t_with(
                "Rejected · HTTP {status}",
                &[("status", &crate::i18n::number(result.get("status").and_then(Value::as_u64).unwrap_or(0)))],
            ),
            theme.danger,
        ),
        _ => (
            if result.get("timedOut") == Some(&json!(true)) {
                t("Timed out")
            } else {
                t("Unreachable")
            },
            theme.danger,
        ),
    }
}

/// `Input size="sm"` at full width.
fn small_input(state: &Entity<InputState>, enabled: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let frame = div()
        .flex_1()
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow())
        .when(!enabled, |d| d.opacity(0.64));
    crate::ui::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx)
        .child(
            Input::new(state)
                .appearance(false)
                .disabled(!enabled)
                .h(px(26.))
                .px(px(9.))
                .py_0()
                .text_size(px(14.)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::is_http;

    #[test]
    fn only_http_urls_are_tested() {
        assert!(is_http("http://localhost:4318/v1/traces"));
        assert!(is_http("HTTPS://collector"));
        assert!(!is_http("http://"));
        assert!(!is_http("collector:4318"));
    }
}
