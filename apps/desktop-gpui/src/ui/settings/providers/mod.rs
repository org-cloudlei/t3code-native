//! Settings → Providers (`ProviderSettingsPanel.tsx`): the instance list beside the selected
//! instance's editor, then usage limit sources, text generators and the Advanced section.
//!
//! The native client shows its one environment, so the web's device tabs, the placeholders for
//! unreachable devices and project overrides have nothing to show here.

mod accent;
pub(crate) mod acp_sessions;
pub(crate) mod add_dialog;
pub(crate) mod auth;
mod auth_setup;
mod auth_terminal;
pub(crate) mod card;
pub(crate) mod codex;
pub(crate) mod drafts;
pub(crate) mod drivers;
pub(crate) mod form;
pub(crate) mod jsx;
pub(crate) mod layout;
pub(crate) mod models;
pub(crate) mod secret_fields;
pub(crate) mod secrets;
pub(crate) mod text_generators;
pub(crate) mod usage;

use super::kit;
use super::{Pane, SettingsView, server_default};
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::i18n::{t, t_parts, t_with};
use crate::state::{Route, Stores};
use crate::ui::widgets::{Typography, lucide, tip};
use drafts::{DraftOptions, Drafts};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashSet;

/// What Providers keeps between renders. Each part's own state lives in its module.
pub(super) struct ProvidersState {
    pub selected: Option<String>,
    /// The instance a request from outside Settings asked for (`targetInstanceId`).
    pub target: Option<String>,
    pub refreshing: bool,
    pub updating_all: bool,
    /// Instances whose update this client dispatched and has not heard back about.
    pub updating: HashSet<String>,
    pub drafts: Drafts,
    /// Instances whose account email shows unblurred (`RedactedSensitiveText`).
    pub revealed: HashSet<String>,
    /// Codex instances whose folded Runtime section is open.
    pub runtime_open: HashSet<String>,
    pub list_scroll: ScrollHandle,
    pub detail_scroll: ScrollHandle,
    pub form: form::FormState,
    pub accent: accent::AccentState,
    pub add: add_dialog::AddState,
    pub auth: auth::AuthState,
    pub codex: codex::CodexState,
    pub models: models::ModelsState,
    pub acp: acp_sessions::AcpSessionsState,
    pub usage: usage::UsageState,
    pub text_generators: text_generators::TextGeneratorsState,
    pub secrets: secrets::SecretsState,
    _subscriptions: Vec<Subscription>,
}

/// A request from outside Settings to show an instance's setup (`openProviderSetup`).
#[derive(Default)]
pub struct ProviderRequest {
    pending: Option<Request>,
}

impl Global for ProviderRequest {}

#[derive(Clone)]
enum Request {
    Instance(String),
}

/// `openProviderSetup`: Settings → Providers with `instance_id` selected.
pub fn open_provider_setup(instance_id: &str, cx: &mut App) {
    cx.set_global(ProviderRequest {
        pending: Some(Request::Instance(instance_id.to_owned())),
    });
    Stores::get(cx).navigate(Route::Settings, cx);
}

impl ProvidersState {
    pub fn new(focus: FocusHandle, window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        if !cx.has_global::<ProviderRequest>() {
            cx.set_global(ProviderRequest::default());
        }
        let subscriptions = vec![cx.observe_global_in::<ProviderRequest>(
            window,
            |this, window, cx| {
                let Some(request) = cx.global_mut::<ProviderRequest>().pending.take() else {
                    return;
                };
                this.select(Pane::Providers, window, cx);
                let Request::Instance(id) = request;
                this.providers.target = Some(id.clone());
                this.providers.selected = Some(id);
                cx.notify();
            },
        )];
        Self {
            selected: None,
            target: None,
            refreshing: false,
            updating_all: false,
            updating: HashSet::new(),
            drafts: Drafts::new(focus),
            revealed: HashSet::new(),
            runtime_open: HashSet::new(),
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            form: Default::default(),
            accent: Default::default(),
            add: Default::default(),
            auth: Default::default(),
            codex: Default::default(),
            models: Default::default(),
            acp: Default::default(),
            usage: Default::default(),
            text_generators: Default::default(),
            secrets: Default::default(),
            _subscriptions: subscriptions,
        }
    }

    /// The text fields Providers owns.
    pub fn inputs(&self, cx: &App) -> Vec<Entity<gpui_kit::component::input::InputState>> {
        let mut inputs = self.drafts.inputs();
        inputs.extend(self.add.inputs(cx));
        inputs.extend(self.models.inputs());
        inputs.extend(self.acp.inputs());
        inputs
    }
}

/// One instance in the list (`InstanceRow`).
#[derive(Clone, Debug)]
pub(crate) struct InstanceRow {
    pub instance_id: String,
    /// The saved `providerInstances` entry; `None` for a default slot never configured.
    pub explicit: Option<Value>,
    pub driver: String,
    pub is_default: bool,
    pub is_dirty: bool,
}

impl InstanceRow {
    pub fn instance(&self) -> Value {
        self.explicit
            .clone()
            .unwrap_or_else(|| json!({"driver": self.driver}))
    }
}

/// The rows `EnvironmentProviderSettings` lists: each driver's default slot (Codex and Claude
/// always, others once configured or enabled), its other instances, then instances of drivers
/// this build does not know.
pub(crate) fn instance_rows(settings: &Value, providers: &[Value], target: Option<&str>) -> Vec<InstanceRow> {
    let instances = settings
        .get("providerInstances")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let visible: Vec<&drivers::Driver> = drivers::DRIVERS
        .iter()
        .filter(|d| {
            d.kind != "cursor"
                || providers
                    .iter()
                    .any(|p| str_field(p, "instanceId") == Some("cursor"))
        })
        .collect();
    let mut rows = Vec::new();
    for driver in &visible {
        let default_id = driver.kind;
        let explicit = instances.get(default_id).cloned();
        let is_dirty = explicit.is_some();
        let has_slot = driver.has_default_instance || is_dirty;
        let instance = explicit
            .clone()
            .unwrap_or_else(|| json!({"driver": driver.kind}));
        if has_slot
            && (driver.kind == "codex"
                || driver.kind == "claudeAgent"
                || is_dirty
                || drivers::instance_enabled(&instance)
                || target == Some(default_id))
        {
            rows.push(InstanceRow {
                instance_id: default_id.to_owned(),
                explicit,
                driver: driver.kind.to_owned(),
                is_default: true,
                is_dirty,
            });
        }
        for (id, instance) in &instances {
            if id == default_id || str_field(instance, "driver") != Some(driver.kind) {
                continue;
            }
            rows.push(InstanceRow {
                instance_id: id.clone(),
                explicit: Some(instance.clone()),
                driver: driver.kind.to_owned(),
                is_default: false,
                is_dirty: false,
            });
        }
    }
    for (id, instance) in &instances {
        let driver = str_field(instance, "driver").unwrap_or_default();
        if visible.iter().any(|d| d.kind == driver) {
            continue;
        }
        rows.push(InstanceRow {
            instance_id: id.clone(),
            explicit: Some(instance.clone()),
            driver: driver.to_owned(),
            is_default: visible.iter().any(|d| d.kind == id),
            is_dirty: false,
        });
    }
    rows
}

/// The width `@container/providers` measures: the settings page's content box.
fn page_width(window: &Window) -> f32 {
    let viewport = f32::from(window.viewport_size().width);
    (viewport - 80. - 240. - 12.).min(896.) - 48.
}

impl SettingsView {
    pub(crate) fn provider_values(&self, cx: &App) -> Vec<Value> {
        self.stores
            .config
            .read(cx)
            .config
            .providers
            .iter()
            .map(|p| p.raw.clone())
            .collect()
    }

    pub(crate) fn live_provider(&self, instance_id: &str, cx: &App) -> Option<Value> {
        self.stores
            .config
            .read(cx)
            .config
            .provider(instance_id)
            .map(|p| p.raw.clone())
    }

    fn provider_rows(&self, cx: &App) -> Vec<InstanceRow> {
        instance_rows(
            self.settings(cx),
            &self.provider_values(cx),
            self.providers.target.as_deref(),
        )
    }

    /// `persistProviderInstance`: upserts `next`, with any settings `patch` riding along. A
    /// failure is a toast.
    pub(crate) fn persist_instance(&self, instance_id: &str, next: Value, patch: Value, cx: &mut App) {
        let reply = self.stores.client.call_with_reply(
            "server.updateSettings",
            json!({
                "patch": patch,
                "providerInstanceMutation": {"operation": "upsert", "instanceId": instance_id, "instance": next},
            }),
        );
        let stores = self.stores.clone();
        cx.spawn(async move |cx| {
            if let Ok(Err(error)) = reply.recv().await {
                cx.update(|cx| {
                    stores.show_toast(
                        Toast::error(t("Could not update provider instance")).error_description(error),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    /// `updateInstance`: turning off the text generation model's instance resets that model.
    pub(crate) fn update_instance(&self, instance_id: &str, previous: &Value, next: Value, cx: &mut App) {
        let disabling = next.get("enabled").and_then(Value::as_bool) == Some(false)
            && drivers::instance_enabled(previous);
        let text_generation = self.server("textGenerationModelSelection", cx);
        let patch = if disabling && str_field(&text_generation, "instanceId") == Some(instance_id) {
            json!({"textGenerationModelSelection": server_default("textGenerationModelSelection")})
        } else {
            json!({})
        };
        self.persist_instance(instance_id, next, patch, cx);
    }

    /// `deleteInstance`: confirms, removes the instance, then cleans up a registry agent's
    /// managed binary.
    pub(crate) fn delete_instance(&self, instance_id: &str, instance: &Value, window: &mut Window, cx: &mut App) {
        let question = t_with(
            "Remove the {provider} provider instance?",
            &[("provider", &drivers::instance_name(instance))],
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            &question,
            Some(&t("Its saved settings, including any custom binary path, will be removed.")),
            &jsx::confirm_answers(),
            cx,
        );
        let stores = self.stores.clone();
        let instance_id = instance_id.to_owned();
        let config = instance.get("config").cloned();
        let registry_agent = (str_field(instance, "driver") == Some("acpRegistry")
            && drivers::config_string(config.as_ref(), "source") != Some("local"))
        .then(|| drivers::config_string(config.as_ref(), "agentId").map(str::to_owned))
        .flatten();
        cx.spawn(async move |cx| {
            if answer.await != Ok(0) {
                return;
            }
            let removed = stores
                .client
                .call_with_reply(
                    "server.updateSettings",
                    json!({"patch": {}, "providerInstanceMutation": {"operation": "remove", "instanceId": instance_id}}),
                )
                .recv()
                .await;
            if let Ok(Err(error)) = removed {
                cx.update(|cx| {
                    stores.show_toast(
                        Toast::error(t("Could not delete provider instance")).error_description(error),
                        cx,
                    )
                });
                return;
            }
            let Some(agent_id) = registry_agent else { return };
            let uninstalled = stores
                .client
                .call_with_reply(
                    "server.uninstallAcpRegistryManagedBinary",
                    json!({"agentId": agent_id}),
                )
                .recv()
                .await;
            if let Ok(Err(error)) = uninstalled {
                cx.update(|cx| {
                    stores.show_toast(
                        Toast::warning(t("Provider deleted, but managed files remain"))
                            .error_description(error),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    /// `resetDefaultInstance`.
    pub(crate) fn reset_default_instance(&self, driver: &str, window: &mut Window, cx: &mut App) {
        let instance = self
            .settings(cx)
            .pointer(&format!("/providerInstances/{driver}"))
            .cloned()
            .unwrap_or_else(|| json!({"driver": driver}));
        let turns_off =
            drivers::instance_enabled(&instance) && !drivers::instance_enabled(&json!({"driver": driver}));
        let question = t_with(
            "Reset the {provider} provider to its defaults?",
            &[("provider", &drivers::instance_name(&instance))],
        );
        let mut detail = t("Its saved settings, including any custom binary path, will be removed.");
        if turns_off {
            detail = format!("{detail} {}", t("It will also be turned off."));
        }
        let answer = window.prompt(PromptLevel::Warning, &question, Some(&detail), &jsx::confirm_answers(), cx);
        let stores = self.stores.clone();
        let driver = driver.to_owned();
        cx.spawn(async move |cx| {
            if answer.await != Ok(0) {
                return;
            }
            let reply = stores
                .client
                .call_with_reply(
                    "server.updateSettings",
                    json!({"patch": {}, "providerInstanceMutation": {"operation": "remove", "instanceId": driver}}),
                )
                .recv()
                .await;
            if let Ok(Err(error)) = reply {
                cx.update(|cx| {
                    stores.show_toast(
                        Toast::error(t("Could not reset provider instance")).error_description(error),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    pub(crate) fn refresh_providers(&mut self, cx: &mut Context<Self>) {
        if self.providers.refreshing {
            return;
        }
        self.providers.refreshing = true;
        let reply = self.stores.client.call_with_reply(
            "server.refreshProviders",
            json!({"refreshModels": true, "reloadSecrets": true}),
        );
        cx.spawn(async move |this, cx| {
            let _ = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.providers.refreshing = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `runProviderUpdate`.
    pub(crate) fn run_provider_update(
        &mut self,
        driver: &str,
        instance_id: &str,
        target_version: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.providers.updating.insert(instance_id.to_owned()) {
            return;
        }
        let mut input = json!({"provider": driver, "instanceId": instance_id});
        if let Some(version) = target_version {
            input["targetVersion"] = json!(version);
        }
        let reply = self.stores.client.call_with_reply("server.updateProvider", input);
        let (instance_id, name) = (
            instance_id.to_owned(),
            crate::model::config::driver_label(driver).to_owned(),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.providers.updating.remove(&instance_id);
                if let Ok(Err(error)) = result {
                    this.stores.show_toast(
                        Toast::error(t_with("Could not update {provider}", &[("provider", &name)]))
                            .error_description(error),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `ProviderUpdatesAction`'s Update all: each driver behind its latest version, once.
    fn update_all_providers(&mut self, cx: &mut Context<Self>) {
        if self.providers.updating_all {
            return;
        }
        let candidates = one_click_candidates(&self.provider_values(cx));
        if candidates.is_empty() {
            return;
        }
        self.providers.updating_all = true;
        let machine = self.environment_label(cx);
        let replies: Vec<_> = candidates
            .iter()
            .map(|(driver, instance)| {
                self.stores.client.call_with_reply(
                    "server.updateProvider",
                    json!({"provider": driver, "instanceId": instance}),
                )
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let (mut failures, mut settled) = (Vec::new(), 0);
            for (reply, (driver, _)) in replies.into_iter().zip(candidates) {
                let Ok(result) = reply.recv().await else { continue };
                settled += 1;
                if let Err(error) = result {
                    let name = crate::model::config::driver_label(&driver);
                    failures.push(format!("{machine} · {name}: {error}"));
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.providers.updating_all = false;
                let count = crate::i18n::number(settled);
                let toast = match failures.len() {
                    _ if settled == 0 => None,
                    0 if settled == 1 => Some(
                        Toast::success(t("Provider updated"))
                            .description(t("New sessions will use the updated provider.")),
                    ),
                    0 => Some(
                        Toast::success(t_with(
                            "{count, plural, one {{count} providers updated} other {{count} providers updated}}",
                            &[("count", &count)],
                        ))
                        .description(t("New sessions will use the updated providers.")),
                    ),
                    failed => {
                        let title = if failed < settled {
                            t_with(
                                "{total, plural, one {{failed} of {total} provider updates failed} other {{failed} of {total} provider updates failed}}",
                                &[("failed", &crate::i18n::number(failed)), ("total", &count)],
                            )
                        } else if settled == 1 {
                            t("Provider update failed")
                        } else {
                            t("Provider updates failed")
                        };
                        Some(Toast::error(title).description(failures.join("\n")))
                    }
                };
                let Some(toast) = toast else {
                    cx.notify();
                    return;
                };
                this.stores.show_toast(toast, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_providers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.providers.drafts.mark();
        let rows = self.provider_rows(cx);
        let target_missing = self.providers.target.is_some()
            && self.providers.selected == self.providers.target
            && !rows.iter().any(|r| Some(&r.instance_id) == self.providers.target.as_ref());
        let selected = self
            .providers
            .selected
            .as_ref()
            .and_then(|id| rows.iter().find(|r| &r.instance_id == id))
            .or_else(|| (!target_missing).then(|| rows.first()).flatten())
            .cloned();
        let section = self.render_providers_section(&rows, selected, target_missing, window, cx);
        let mut sections = vec![section];
        sections.extend(self.render_usage_sources(window, cx));
        sections.extend(self.render_text_generators(window, cx));
        sections.push(self.render_providers_advanced(window, cx));
        self.providers.drafts.sweep();
        sections
    }

    fn render_providers_section(
        &mut self,
        rows: &[InstanceRow],
        selected: Option<InstanceRow>,
        target_missing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let wide = page_width(window) >= 768.;
        let selected_id = selected.as_ref().map(|r| r.instance_id.clone());
        let mut list: Vec<AnyElement> = rows
            .iter()
            .map(|row| {
                self.render_instance_list_row(row, selected_id.as_deref() == Some(&row.instance_id), window, cx)
            })
            .collect();
        let (hover, foreground) = (theme.muted.opacity(0.25), theme.foreground);
        list.push(
            h_flex()
                .id("add-provider-row")
                .w_full()
                .px_4()
                .py_3()
                .gap_3()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(foreground))
                .child(lucide(Lucide::Plus).size(px(16.)).flex_none())
                .child(crate::i18n::t_jsx("Add provider"))
                .on_click(cx.listener(|this, _, window, cx| this.open_add_provider_dialog(window, cx)))
                .into_any_element(),
        );
        let detail: AnyElement = match &selected {
            Some(row) => v_flex()
                .gap_6()
                .py_4()
                .children(self.render_instance_editor(row, window, cx))
                .into_any_element(),
            None => div()
                .p_6()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(if target_missing {
                    t("This provider instance is no longer available on this device.")
                } else {
                    t("No providers configured.")
                })
                .into_any_element(),
        };
        let border = theme.border.opacity(0.6);
        let list_column = div()
            .bg(theme.muted.opacity(0.1))
            .border_color(border)
            .map(|d| if wide { d.border_r_1() } else { d.border_b_1() })
            .child(
                v_flex()
                    .id("providers-list")
                    .when(wide, |d| d.size_full().overflow_y_scroll().track_scroll(&self.providers.list_scroll))
                    .child(layout::divided(list, cx)),
            );
        let card = div()
            .rounded(px(12.))
            .border_1()
            .border_color(border)
            .bg(layout::card_bg(cx))
            .shadow(kit::shadow_xs())
            .overflow_hidden();
        let card = if wide {
            let viewport = f32::from(window.viewport_size().height);
            let height = (viewport - 176.).clamp(512., 704.);
            card.h(px(height)).child(
                h_flex()
                    .size_full()
                    .items_start()
                    .child(list_column.w(px(272.)).h_full().flex_none().relative().child(
                        crate::ui::widgets::scrollbar("providers-list-scrollbar", &self.providers.list_scroll, cx),
                    ))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                div()
                                    .id("provider-detail")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.providers.detail_scroll)
                                    .child(detail),
                            )
                            .child(crate::ui::widgets::scrollbar(
                                "provider-detail-scrollbar",
                                &self.providers.detail_scroll,
                                cx,
                            )),
                    ),
            )
        } else {
            card.child(v_flex().child(list_column).child(div().min_w_0().child(detail)))
        };
        let refresh = self.render_refresh_button(cx);
        let updates = self.render_update_all(cx);
        let add = div()
            .child(
                kit::ghost_icon_button("add-provider", Lucide::Plus, 24., 14., cx)
                    .tooltip(tip(crate::i18n::t_jsx("Add provider")))
                    .on_click(cx.listener(|this, _, window, cx| this.open_add_provider_dialog(window, cx))),
            )
            .into_any_element();
        v_flex()
            .gap(px(10.))
            .child(layout::section_header(
                t("Providers"),
                None,
                Some(add),
                Some(
                    h_flex()
                        .mr(px(-8.))
                        .min_w_0()
                        .gap_2()
                        .children(updates)
                        .child(refresh)
                        .into_any_element(),
                ),
                cx,
            ))
            .child(v_flex().gap_1().child(card))
            .into_any_element()
    }

    /// The refresh button and "Checked 5m ago" (`ProviderLastChecked`).
    fn render_refresh_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let checked = self
            .stores
            .config
            .read(cx)
            .config
            .providers
            .iter()
            .filter_map(|p| str_field(&p.raw, "checkedAt"))
            .max()
            .map(str::to_owned);
        let refreshing = self.providers.refreshing;
        let label: Option<AnyElement> = if refreshing {
            Some(div().child(t("Refreshing providers")).into_any_element())
        } else {
            checked.map(|at| {
                let Some((time, suffix)) = super::diagnostics::elapsed(&at) else {
                    return div().child(crate::i18n::t_jsx("Checked unavailable")).into_any_element();
                };
                if !suffix {
                    return div().child(t_with("Checked {time}", &[("time", &time)])).into_any_element();
                }
                h_flex()
                    .children(t_parts("Checked <span>{2}</span> ago").into_iter().map(|part| match part {
                        crate::i18n::Rich::Text(text) => div().child(text.replace(' ', "\u{a0}")).into_any_element(),
                        _ => layout::code(time.clone(), cx).into_any_element(),
                    }))
                    .into_any_element()
            })
        };
        kit::ghost_button("refresh-providers", Some(Lucide::RefreshCw), 14., "", cx)
            .when(refreshing, |d| d.opacity(0.64))
            .tooltip(tip(crate::i18n::t_jsx("Refresh provider status")))
            .children(label.map(|label| div().min_w_0().truncate().child(label)))
            .text_color(theme.muted_foreground)
            .on_click(cx.listener(|this, _, _, cx| this.refresh_providers(cx)))
            .into_any_element()
    }

    fn render_update_all(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let providers = self.provider_values(cx);
        let candidates = one_click_candidates(&providers);
        if candidates.is_empty() && !self.providers.updating_all {
            return None;
        }
        let names = candidates
            .iter()
            .map(|(driver, _)| crate::model::config::driver_label(driver).to_owned())
            .collect::<Vec<_>>()
            .join(", ");
        let label = format!("{}: {names}", self.environment_label(cx));
        Some(
            kit::ghost_button(
                "update-all-providers",
                None,
                14.,
                if self.providers.updating_all {
                    crate::i18n::t_jsx("Updating…")
                } else {
                    crate::i18n::t_jsx("Update all")
                },
                cx,
            )
            .when(self.providers.updating_all, |d| d.opacity(0.64))
            .tooltip(tip(label))
            .on_click(cx.listener(|this, _, _, cx| this.update_all_providers(cx)))
            .into_any_element(),
        )
    }

    /// The Advanced section: the health check interval and the idle compaction default.
    fn render_providers_advanced(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let settings = self.settings(cx).clone();
        let resolved = super::maintenance::resolve_activity(&settings);
        let preset = super::maintenance::resolve_activity(&json!({
            "backgroundActivity": {"schemaVersion": 1, "profile": resolved.profile, "overrides": {}}
        }));
        let seconds = resolved.intervals[1] / 1000;
        let default_seconds = preset.intervals[1] / 1000;
        let stores = self.stores.clone();
        let commit_settings = settings.clone();
        let input = self.providers.drafts.input(
            "provider-health-interval",
            &seconds.to_string(),
            "",
            DraftOptions {
                align: Some(TextAlign::Center),
                ..Default::default()
            },
            window,
            cx,
            move |text, _, _| {
                let seconds = text
                    .replace(',', "")
                    .trim()
                    .parse::<f64>()
                    .map_or(0, |s| s.round().max(0.) as u64);
                commit_health_interval(&stores, &commit_settings, seconds);
                true
            },
        );
        let (step_stores, step_settings) = (self.stores.clone(), settings.clone());
        let field = super::maintenance::number_field(
            "provider-health-check-interval",
            &input,
            58.,
            None,
            move |delta, _, _| {
                let next = (seconds as i64 + delta * 30).max(0) as u64;
                commit_health_interval(&step_stores, &step_settings, next);
            },
            cx,
        );
        let (reset_stores, reset_settings) = (self.stores.clone(), settings.clone());
        let health = kit::row(
            "provider-health-check-interval",
            h_flex()
                .gap(px(6.))
                .child(t("Health check interval"))
                .child(layout::info_button(
                    "provider-health-policy",
                    t("This interval is configured here, then the shared Background activity policy decides whether provider probes may run when the timer fires. Custom intervals appear as Advanced in Maintenance settings."),
                    cx,
                )),
        )
        .desc(t("Refresh provider status, versions, and models in the background. Set to 0 to disable."))
        .reset(seconds != default_seconds, move |_, _| {
            super::patch(
                &reset_stores,
                health_override(&reset_settings, None),
            )
        })
        .control(
            h_flex()
                .gap_2()
                .child(field)
                .child(div().tw_xs().text_color(theme.muted_foreground).child(crate::i18n::t_jsx("seconds"))),
        );
        let mode = settings
            .get("idleCompaction")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| match settings.get("compactIdleThreads") {
                Some(Value::String(mode)) => mode.clone(),
                Some(Value::Bool(true)) => "beforeCacheExpires".into(),
                _ => "onReturn".into(),
            });
        let (reset_stores, pick_stores) = (self.stores.clone(), self.stores.clone());
        let compact = kit::row("compact-idle-threads", t("Compact idle threads"))
            .desc(t("When to compact an idle Claude thread over 200,000 tokens: after you return, just before its prompt cache expires, or never. Each Claude provider can override this."))
            .reset(mode != "onReturn", move |_, _| {
                super::patch(
                    &reset_stores,
                    json!({"idleCompaction": "onReturn", "compactIdleThreads": false}),
                )
            })
            .select(
                kit::select(
                    "compact-idle-threads",
                    drivers::IDLE_COMPACTION_MODES
                        .iter()
                        .map(|mode| kit::choice(*mode, drivers::idle_compaction_label(mode)))
                        .collect(),
                    mode,
                    move |value, _, _| {
                        super::patch(
                            &pick_stores,
                            json!({"idleCompaction": value.as_ref(), "compactIdleThreads": value.as_ref() == "beforeCacheExpires"}),
                        )
                    },
                )
                .width(224.),
            );
        kit::section(t("Advanced"))
            .child(health)
            .child(compact)
            .into_any_element()
    }

    /// The dialog of the Providers page that is open, if any, over the settings modal.
    pub(super) fn render_provider_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pane != Pane::Providers {
            return None;
        }
        self.render_add_provider_dialog(window, cx)
            .or_else(|| self.render_codex_dialog(window, cx))
            .or_else(|| self.render_models_dialog(window, cx))
            .or_else(|| self.render_usage_dialog(window, cx))
            .or_else(|| self.render_text_generator_dialog(window, cx))
            .or_else(|| self.render_acp_dialog(window, cx))
    }
}

/// `backgroundActivityOverrideSettings` for the provider health interval; `None` drops the
/// override back to the shared policy's value.
fn health_override(settings: &Value, seconds: Option<u64>) -> Value {
    let resolved = super::maintenance::resolve_activity(settings);
    let activity = settings.get("backgroundActivity");
    let selection = activity
        .and_then(|a| str_field(a, "profile"))
        .unwrap_or("balanced");
    let base = if selection == "custom" {
        activity
            .and_then(|a| str_field(a, "baseProfile"))
            .unwrap_or("balanced")
    } else {
        selection
    };
    let base = if matches!(base, "balanced" | "performance" | "battery-saver") {
        base
    } else {
        "balanced"
    };
    let mut overrides = serde_json::Map::new();
    let keys = [
        "automaticGitFetchInterval",
        "providerHealthRefreshInterval",
        "hostPowerMonitorActiveInterval",
        "hostPowerMonitorIdleInterval",
    ];
    for (key, ms) in keys.iter().zip(resolved.intervals) {
        overrides.insert((*key).into(), json!(ms));
    }
    let pauses = [
        "pauseWhenHostLocked",
        "pauseWhenHostLowPower",
        "pauseWhenClientLowPower",
        "pauseWhenOnBattery",
    ];
    for (key, on) in pauses.iter().zip(resolved.pauses) {
        overrides.insert((*key).into(), json!(on));
    }
    match seconds {
        Some(seconds) => {
            overrides.insert("providerHealthRefreshInterval".into(), json!(seconds * 1000));
        }
        None => {
            overrides.remove("providerHealthRefreshInterval");
        }
    }
    json!({"backgroundActivity": {
        "schemaVersion": 1,
        "profile": "custom",
        "baseProfile": base,
        "overrides": overrides,
    }})
}

fn commit_health_interval(stores: &Stores, settings: &Value, seconds: u64) {
    let resolved = super::maintenance::resolve_activity(settings);
    if seconds * 1000 != resolved.intervals[1] {
        super::patch(stores, health_override(settings, Some(seconds)));
    }
}

/// `collectProviderUpdateCandidates` filtered by `canOneClickUpdateProviderCandidate`, as
/// (driver, instance) pairs.
fn one_click_candidates(providers: &[Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for provider in providers {
        let latest = provider
            .pointer("/compatibilityAdvisory/latestVersionStatus")
            .and_then(Value::as_str);
        let advisory = provider.get("versionAdvisory");
        let candidate = provider.get("enabled").and_then(Value::as_bool) != Some(false)
            && !matches!(latest, Some("broken" | "unsupported"))
            && advisory.and_then(|a| str_field(a, "status")) == Some("behind_latest")
            && advisory.and_then(|a| str_field(a, "latestVersion")).is_some()
            && advisory.and_then(|a| a.get("canUpdate")).and_then(Value::as_bool) == Some(true)
            && advisory.and_then(|a| str_field(a, "updateCommand")).is_some()
            && !drivers::update_active(provider);
        let (Some(driver), Some(instance)) =
            (str_field(provider, "driver"), str_field(provider, "instanceId"))
        else {
            continue;
        };
        if candidate && !out.iter().any(|(d, _)| d == driver) {
            out.push((driver.to_owned(), instance.to_owned()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{health_override, instance_rows};
    use serde_json::json;

    #[test]
    fn rows_list_default_slots_then_instances() {
        let settings = json!({"providerInstances": {
            "codex_work": {"driver": "codex", "displayName": "Work"},
            "grok": {"driver": "grok", "enabled": true},
            "fork": {"driver": "forked"},
        }});
        let ids: Vec<String> = instance_rows(&settings, &[], None)
            .into_iter()
            .map(|r| r.instance_id)
            .collect();
        assert_eq!(ids, ["codex", "codex_work", "claudeAgent", "grok", "fork"]);
        let targeted: Vec<String> = instance_rows(&json!({}), &[], Some("pi"))
            .into_iter()
            .map(|r| r.instance_id)
            .collect();
        assert_eq!(targeted, ["codex", "claudeAgent", "pi"]);
    }

    #[test]
    fn health_override_pins_every_interval() {
        let patch = health_override(&json!({}), Some(120));
        assert_eq!(
            patch.pointer("/backgroundActivity/overrides/providerHealthRefreshInterval"),
            Some(&json!(120_000))
        );
        assert_eq!(
            patch.pointer("/backgroundActivity/baseProfile"),
            Some(&json!("balanced"))
        );
    }
}
