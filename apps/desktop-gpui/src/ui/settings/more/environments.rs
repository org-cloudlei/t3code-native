//! Settings → Environments (`ConnectionsSettings.tsx`'s environments view): the local
//! environment switch (`LocalEnvironmentSetting.tsx`), the saved environments as a map
//! (`EnvironmentsMap.tsx`) or a list (`SavedEnvironmentRows.tsx`, `EnvironmentRow.tsx`,
//! `EnvironmentRoutesList.tsx`), and load balancing (`LoadBalancingSettings.tsx`).

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::super::kit;
use super::map::MapState;
use crate::environment::diagnosis::{self, Diagnosis, HopResult};
use crate::environment::routes::route_label;
use crate::environment::store::EnvironmentView;
use crate::environment::{EnvId, Phase};
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::details::overlay;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shown {
    Map,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Fold {
    Routes,
    Permissions,
    Diagnosis,
}

/// What `GET /api/auth/session` said about this client's session on an environment.
pub(super) enum Session {
    Loading,
    Failed,
    Loaded(Value),
}

pub struct EnvironmentsPane {
    pub(super) stores: Stores,
    pub(super) picked: Option<Shown>,
    pub(super) map: MapState,
    /// Rows whose routes, permissions or diagnosis are open; `closed` overrides a fold the map
    /// opens by default.
    pub(super) folds: HashSet<(EnvId, Fold)>,
    pub(super) closed: HashSet<(EnvId, Fold)>,
    pub(super) sessions: HashMap<EnvId, Session>,
    pub(super) load_balancing_open: bool,
    pub(super) pull_request_routing_open: bool,
    /// T3 Connect machines being added.
    pub(super) connecting: HashSet<EnvId>,
    /// Each link host's `peerLinks.list`.
    pub(super) peer_links: HashMap<EnvId, super::linked::PeerLinks>,
    /// The link being forgotten.
    pub(super) forgetting: Option<String>,
    _subscriptions: Vec<Subscription>,
}

/// `AUTH_SCOPE_OPTIONS`' scopes and titles (`packages/shared/src/authScopeOptions.ts`).
const SCOPES: &[(&str, &str)] = &[
    ("orchestration:read", "View environment"),
    ("orchestration:operate", "Operate tasks"),
    ("settings:write", "Change environment settings"),
    ("providers:manage", "Manage providers"),
    ("environment:maintain", "Maintain environment"),
    ("preview:operate", "Control previews"),
    ("diagnostics:read", "View diagnostics and usage"),
    ("terminal:read", "View terminals"),
    ("terminal:operate", "Use terminals"),
    ("source-control:write", "Change source control"),
    ("filesystem:read", "Read files"),
    ("filesystem:write", "Write files"),
    ("access:read", "View access"),
    ("access:write", "Manage access"),
    ("relay:read", "View relay"),
    ("relay:write", "Manage relay"),
    ("relay:configure", "Configure relay (admin)"),
];

/// `savedBackendStatus`: the short status a row shows, and whether it reads as an error.
pub(super) fn status_text(view: &EnvironmentView) -> (String, bool) {
    if !view.enabled && view.phase != Phase::Unsupported {
        return (t("Off"), false);
    }
    let error = view.state.error().map(str::to_owned);
    match view.phase {
        Phase::Connected => (t("Connected"), false),
        Phase::Connecting => (t("Connecting"), false),
        Phase::Reconnecting if view.state.awaiting_approval() => (
            error.unwrap_or_else(|| t("Waiting for approval")),
            false,
        ),
        Phase::Reconnecting => match error {
            Some(error) => (t_with("Reconnecting: {error}", &[("error", &error)]), true),
            None => (t("Reconnecting"), true),
        },
        Phase::Unsupported => (t("Client not supported"), false),
        Phase::Error => match error {
            Some(error) => (t_with("Connection failed: {error}", &[("error", &error)]), true),
            None => (t("Connection failed"), true),
        },
        Phase::Available => (t("Not connected"), false),
    }
}

/// `connectionStatusText`, the row's tooltip.
fn status_tooltip(view: &EnvironmentView) -> String {
    if !view.enabled {
        return t("Switched off");
    }
    let error = view.state.error();
    match view.phase {
        Phase::Available => t("Available"),
        Phase::Connecting => t("Connecting..."),
        Phase::Reconnecting if view.state.awaiting_approval() => error
            .map_or_else(|| t("Waiting for approval on the host"), str::to_owned),
        Phase::Reconnecting => match error {
            Some(error) => t_with("Failed to connect. Reconnecting... Reason: {error}", &[("error", error)]),
            None => t("Reconnecting..."),
        },
        Phase::Connected => t("Connected"),
        Phase::Unsupported => t("Client not supported"),
        Phase::Error => match error {
            Some(error) => t_with("Connection failed. Reason: {error}", &[("error", error)]),
            None => t("Connection failed"),
        },
    }
}

/// `connectionStatusTitle`.
pub(super) fn status_title(view: &EnvironmentView) -> String {
    if view.state.awaiting_approval() {
        return t("Waiting for approval");
    }
    if view.phase == Phase::Reconnecting && view.state.error().is_some() {
        return t("Failed to connect. Reconnecting...");
    }
    match view.phase {
        Phase::Available => t("Available"),
        Phase::Connecting => t("Connecting..."),
        Phase::Reconnecting => t("Reconnecting..."),
        Phase::Connected => t("Connected"),
        Phase::Unsupported => t("Client not supported"),
        Phase::Error => t("Connection failed"),
    }
}

/// `environmentTransportLabel`.
pub(super) fn transport_label(view: &EnvironmentView) -> String {
    if view.is_primary() {
        return t("This machine");
    }
    let routes = view.routes();
    if routes.len() > 1 {
        let active = view
            .state
            .active_route
            .as_deref()
            .filter(|_| view.connected())
            .and_then(|id| routes.iter().find(|r| r.id() == id));
        return match active {
            Some(route) => t_with("via {route}", &[("route", &route_label(route))]),
            None => route_label(&routes[0]),
        };
    }
    if view.saved.as_ref().is_some_and(|s| s.relay_managed()) {
        return t("T3 Connect");
    }
    if let [crate::environment::catalog::SavedRoute::Ssh { target, .. }] = routes {
        return format!("SSH {}", crate::environment::ssh::format_target(target));
    }
    routes
        .first()
        .and_then(|r| r.http_base_url())
        .map(str::to_owned)
        .unwrap_or_else(|| t("Remote link"))
}

/// `useConnectionDiagnosis`.
pub(super) fn diagnosis_of(view: &EnvironmentView) -> Option<Diagnosis> {
    view.diagnosis()
}

impl EnvironmentsPane {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![
            cx.observe(&stores.environments, |this, _, cx| {
                this.refresh_sessions(cx);
                cx.notify();
            }),
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            cx.observe(&stores.prefs, |_, _, cx| cx.notify()),
        ];
        // The list asks T3 Connect for the account's machines when it opens.
        let cloud = &stores.environments.read(cx).cloud;
        if cloud.signed_in() && !cloud.discovery.listed && !cloud.discovery.refreshing {
            stores.refresh_relay_discovery(cx);
        }
        Self {
            map: MapState::new(window, cx),
            stores,
            picked: None,
            folds: HashSet::new(),
            closed: HashSet::new(),
            sessions: HashMap::new(),
            load_balancing_open: false,
            pull_request_routing_open: false,
            connecting: HashSet::new(),
            peer_links: HashMap::new(),
            forgetting: None,
            _subscriptions: subscriptions,
        }
    }

    /// `CloudRemoteEnvironmentRows`: the account's machines not added yet, the listing's
    /// problem, or the empty state when nothing is saved either.
    pub(super) fn render_cloud_rows(
        &self,
        views: &[EnvironmentView],
        only: Option<&EnvId>,
        nothing_saved: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !crate::environment::cloud::available() {
            return if nothing_saved && only.is_none() {
                vec![self.render_empty(false, cx)]
            } else {
                Vec::new()
            };
        }
        let pane = cx.entity().downgrade();
        let rows = super::connect::cloud_rows(
            &self.stores,
            views,
            only,
            &self.connecting,
            move |discovered, cx| {
                let _ = pane.update(cx, |this, cx| {
                    this.stores.connect_relay_environment(&discovered.environment, cx);
                });
            },
            cx,
        );
        if !rows.is_empty() || only.is_some() || !nothing_saved {
            return rows;
        }
        let discovery = &self.stores.environments.read(cx).cloud.discovery;
        if discovery.refreshing && discovery.environments.is_empty() {
            return vec![super::connect::skeleton(cx)];
        }
        match super::connect::discovery_problem(&self.stores, cx) {
            Some(problem) => vec![problem],
            None => vec![self.render_empty(true, cx)],
        }
    }

    pub(super) fn fold_open(&self, env: &EnvId, fold: Fold, default: bool) -> bool {
        let key = (env.clone(), fold);
        if default {
            !self.closed.contains(&key)
        } else {
            self.folds.contains(&key)
        }
    }

    pub(super) fn toggle_fold(&mut self, env: &EnvId, fold: Fold, default: bool, cx: &mut Context<Self>) {
        let key = (env.clone(), fold);
        let open = self.fold_open(env, fold, default);
        if default {
            if open {
                self.closed.insert(key);
            } else {
                self.closed.remove(&key);
            }
        } else if open {
            self.folds.remove(&key);
        } else {
            self.folds.insert(key);
        }
        if fold == Fold::Permissions && !open {
            self.load_session(env, cx);
        }
        cx.notify();
    }

    /// `useEnvironmentSessionState`: asked when the permissions open, and again on reconnect.
    pub(super) fn load_session(&mut self, env: &EnvId, cx: &mut Context<Self>) {
        if !self.stores.environments.read(cx).phase(env).eq(&Phase::Connected) {
            self.sessions.remove(env);
            return;
        }
        self.sessions.insert(env.clone(), Session::Loading);
        let reply = self.stores.client.on(env).http("GET", "/api/auth/session", None);
        let env = env.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.sessions.insert(
                    env,
                    match result {
                        Ok(Ok(value)) => Session::Loaded(value),
                        _ => Session::Failed,
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        let open: Vec<EnvId> = self
            .folds
            .iter()
            .filter(|(_, fold)| *fold == Fold::Permissions)
            .map(|(env, _)| env.clone())
            .collect();
        for env in open {
            let connected = self.stores.environments.read(cx).phase(&env) == Phase::Connected;
            match (self.sessions.get(&env), connected) {
                (None | Some(Session::Failed), true) => self.load_session(&env, cx),
                (Some(_), false) => {
                    self.sessions.remove(&env);
                }
                _ => {}
            }
        }
    }

    fn render_local(&self, cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.stores.environments.read(cx).local_running;
        let stores = self.stores.clone();
        kit::row("local-environment", t("Local environment"))
            .desc(t(if enabled {
                "Run agents on this computer. Turn off to use T3 Code only with remote environments."
            } else {
                "Turned off. Agents only run in remote environments."
            }))
            .control(kit::switch(
                "local-environment",
                enabled,
                true,
                move |_, window, cx| LocalConfirm::open(&stores, enabled, window, cx),
                cx,
            ))
            .into_any_element()
    }

    fn render_toggle(&self, shown: Shown, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let segment = |id: &'static str, label: String, value: Shown, cx: &mut Context<Self>| {
            let selected = shown == value;
            let foreground = theme.foreground;
            div()
                .id(id)
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .rounded(px(6.))
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .map(|d| {
                    if selected {
                        d.bg(theme.background)
                            .shadow(kit::shadow_xs())
                            .text_color(theme.foreground)
                    } else {
                        d.text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(foreground))
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.picked = Some(value);
                    cx.notify();
                }))
                .child(label)
        };
        h_flex()
            .id("environments-view")
            .ml_1()
            .p_0p5()
            .gap_0p5()
            .rounded(px(8.))
            .bg(theme.input.opacity(0.4))
            .child(segment("environments-map", t_ctx("Map", "view switch: show machines as a diagram"), Shown::Map, cx))
            .child(segment("environments-list", t_ctx("List", "view switch: show items as a list"), Shown::List, cx))
            .into_any_element()
    }

    /// `SavedBackendListRow`: one saved environment with its switch, menu and folds.
    pub(super) fn render_saved_row(
        &self,
        view: &EnvironmentView,
        routes_open_by_default: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let env = view.id.clone();
        let enabled = view.enabled && view.phase != Phase::Unsupported;
        let (status, error_tone) = status_text(view);
        let diagnosis = diagnosis_of(view);
        let routes_open = self.fold_open(&env, Fold::Routes, routes_open_by_default);
        let permissions_open = self.fold_open(&env, Fold::Permissions, false);
        let diagnosis_open = self.fold_open(&env, Fold::Diagnosis, false);
        let route_count = view.routes().len();
        let subtitle_text = [
            Some(transport_label(view)),
            diagnosis.is_none().then_some(status),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let muted = theme.muted_foreground;
        let foreground = theme.foreground;
        let fold_button = |id: SharedString, label: String, open: bool, fold: Fold, cx: &mut Context<Self>| {
            let env = env.clone();
            h_flex()
                .id(id)
                .flex_none()
                .gap_0p5()
                .rounded(px(2.))
                .text_color(muted)
                .cursor_pointer()
                .hover(move |s| s.text_color(foreground))
                .child(label)
                .child(
                    lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight })
                        .size(px(12.))
                        .flex_none(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_fold(&env, fold, routes_open_by_default && fold == Fold::Routes, cx)
                }))
        };
        let subtitle = h_flex()
            .min_w_0()
            .gap_1()
            .tw_xs()
            .text_color(muted)
            .child(
                div()
                    .id(SharedString::from(format!("environment-status-{env}")))
                    .min_w_0()
                    .truncate()
                    .when(enabled && error_tone && diagnosis.is_none(), |d| {
                        d.text_color(theme.danger)
                    })
                    .tooltip(tip(status_tooltip(view)))
                    .child(subtitle_text),
            )
            .child(div().flex_none().child("·"))
            .child(fold_button(
                SharedString::from(format!("environment-routes-{env}")),
                if route_count == 1 {
                    t("Routes")
                } else {
                    t_with(
                        "{count, plural, one {{count} route} other {{count} routes}}",
                        &[("count", &crate::i18n::number(route_count))],
                    )
                },
                routes_open,
                Fold::Routes,
                cx,
            ))
            .child(div().flex_none().child("·"))
            .child(fold_button(
                SharedString::from(format!("environment-permissions-{env}")),
                t("Permissions"),
                permissions_open,
                Fold::Permissions,
                cx,
            ));
        let below = diagnosis.as_ref().map(|diagnosis| {
            self.render_diagnosis_summary(view, diagnosis, diagnosis_open, cx)
        });
        let mut detail: Vec<AnyElement> = Vec::new();
        if let (Some(diagnosis), true) = (&diagnosis, diagnosis_open) {
            detail.push(self.render_diagnosis_panel(view, diagnosis, cx));
        }
        if routes_open {
            detail.push(self.render_routes(view, cx));
        }
        if permissions_open {
            detail.push(self.render_permissions(view, cx));
        }
        let stores = self.stores.clone();
        let switch_env = env.clone();
        let switch = div()
            .id(SharedString::from(format!("environment-switch-tip-{env}")))
            .tooltip(tip(t(if enabled { "Switch off" } else { "Switch on" })))
            .child(kit::switch(
                SharedString::from(format!("environment-switch-{env}")),
                enabled,
                view.phase != Phase::Unsupported || view.saved.as_ref().is_some_and(|s| s.has_direct_route()),
                move |checked, _, cx| stores.set_environment_enabled(&switch_env, checked, cx),
                cx,
            ));
        let menu = self.render_row_menu(view, routes_open, routes_open_by_default, cx);
        environment_row(view.machine_icon(), view.label.clone(), !enabled, cx)
            .subtitle(subtitle.into_any_element())
            .below(below)
            .controls(vec![switch.into_any_element(), menu])
            .detail(detail)
            .into_any_element()
    }

    fn render_row_menu(
        &self,
        view: &EnvironmentView,
        routes_open: bool,
        routes_open_by_default: bool,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let env = view.id.clone();
        let label = view.label.clone();
        let relay = view.saved.as_ref().is_some_and(|s| s.relay_managed());
        let trace = view
            .state
            .last_failure
            .as_ref()
            .and_then(|f| f.trace_id.clone());
        let pane = _cx.entity().downgrade();
        let stores = self.stores.clone();
        Popover::new(SharedString::from(format!("environment-menu-{env}")))
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(popup::trigger(
                kit::ghost_icon_button(
                    SharedString::from(format!("environment-more-{env}")),
                    Lucide::Ellipsis,
                    24.,
                    14.,
                    _cx,
                )
                .rounded(px(6.)),
            ))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let close = {
                    let popover = popover.clone();
                    move |window: &mut Window, cx: &mut App| {
                        popover.update(cx, |state, cx| state.dismiss(window, cx))
                    }
                };
                let mut items: Vec<AnyElement> = Vec::new();
                if !relay {
                    let (env, label, stores, close) = (env.clone(), label.clone(), stores.clone(), close.clone());
                    items.push(
                        popup::item("environment-rename", cx)
                            .child(lucide(Lucide::Pencil).size(px(16.)))
                            .child(jsx("Rename…"))
                            .on_click(move |_, window, cx| {
                                close(window, cx);
                                RenameDialog::open(&stores, &env, &label, window, cx);
                            })
                            .into_any_element(),
                    );
                }
                {
                    let (env, pane, close) = (env.clone(), pane.clone(), close.clone());
                    items.push(
                        popup::item("environment-routes", cx)
                            .child(lucide(Lucide::Route).size(px(16.)))
                            .child(t(if routes_open { "Hide routes" } else { "Routes" }))
                            .on_click(move |_, window, cx| {
                                close(window, cx);
                                let _ = pane.update(cx, |this, cx| {
                                    this.toggle_fold(&env, Fold::Routes, routes_open_by_default, cx)
                                });
                            })
                            .into_any_element(),
                    );
                }
                if let Some(trace) = trace.clone() {
                    let close = close.clone();
                    items.push(
                        popup::item("environment-trace", cx)
                            .child(div().size(px(16.)))
                            .child(t("Copy trace ID"))
                            .on_click(move |_, window, cx| {
                                close(window, cx);
                                cx.write_to_clipboard(ClipboardItem::new_string(trace.clone()));
                            })
                            .into_any_element(),
                    );
                }
                items.push(popup::separator(cx).into_any_element());
                {
                    let (env, label, stores, close) = (env.clone(), label.clone(), stores.clone(), close.clone());
                    let danger = cx.theme().danger;
                    items.push(
                        popup::item("environment-remove", cx)
                            .text_color(danger)
                            .child(div().size(px(16.)))
                            .child(t("Remove from this device…"))
                            .on_click(move |_, window, cx| {
                                close(window, cx);
                                confirm_remove(&stores, &env, &label, window, cx);
                            })
                            .into_any_element(),
                    );
                }
                popup::menu(cx).children(items)
            })
            .into_any_element()
    }

    /// `ConnectionDiagnosisSummary`.
    fn render_diagnosis_summary(
        &self,
        view: &EnvironmentView,
        diagnosis: &Diagnosis,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let env = view.id.clone();
        let retry_at = view
            .state
            .retry_at
            .filter(|_| view.state.phase == crate::environment::SupervisorPhase::Backoff);
        let attempt = view.state.attempt;
        let now = chrono::Utc::now().timestamp_millis();
        let mut parts: Vec<AnyElement> = Vec::new();
        if let Some(at) = retry_at {
            let seconds = ((at - now) as f64 / 1000.).ceil() as i64;
            parts.push(
                div()
                    .child(if seconds > 0 {
                        t_with("retrying in {seconds}s", &[("seconds", &crate::i18n::number(seconds))])
                    } else {
                        t("retrying")
                    })
                    .into_any_element(),
            );
            if attempt > 0 {
                parts.push(div().child("·").into_any_element());
            }
        }
        if attempt > 0 {
            parts.push(div().child(crate::i18n::t_text("attempt {1}", &[&attempt.to_string()], None)).into_any_element());
        }
        if retry_at.is_some() || attempt > 0 {
            parts.push(div().child("·").into_any_element());
        }
        let foreground = theme.foreground;
        parts.push(
            h_flex()
                .id(SharedString::from(format!("environment-details-{env}")))
                .gap_0p5()
                .cursor_pointer()
                .hover(move |s| s.text_color(foreground))
                .child(t("Details"))
                .child(
                    lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight })
                        .size(px(12.)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_fold(&env, Fold::Diagnosis, false, cx)
                }))
                .into_any_element(),
        );
        v_flex()
            .tw_xs()
            .child(div().text_color(theme.danger).child(diagnosis.headline.clone()))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .text_color(theme.muted_foreground)
                    .children(parts),
            )
            .into_any_element()
    }

    /// `ConnectionDiagnosisPanel`.
    fn render_diagnosis_panel(
        &self,
        view: &EnvironmentView,
        diagnosis: &Diagnosis,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let mono = theme.mono_font_family.clone();
        let hops = diagnosis.hops.iter().map(|(_, label, result)| {
            let (mark, note) = match result {
                HopResult::Ok => ("✓", String::new()),
                HopResult::Failed => ("✕", t_ctx("Failed", "connection hop status")),
                HopResult::Unchecked => ("–", t("Not checked")),
            };
            h_flex()
                .gap_2()
                .text_color(if *result == HopResult::Failed {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .child(div().w(px(12.)).flex().justify_center().child(mark))
                .child(
                    div()
                        .when(*result == HopResult::Ok, |d| d.text_color(theme.foreground))
                        .child(label.clone()),
                )
                .child(div().child(note))
        });
        let steps = diagnosis.steps.iter().enumerate().map(|(index, step)| {
            h_flex()
                .items_start()
                .gap_1()
                .child(div().w(px(12.)).child(format!("{}.", index + 1)))
                .child(div().flex_1().min_w_0().child(step.clone()))
        });
        let facts = diagnosis.facts.iter().map(|(label, value)| {
            h_flex()
                .items_start()
                .gap_3()
                .child(div().flex_none().w(px(96.)).child(label.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(theme.foreground)
                        .child(value.clone()),
                )
        });
        let env = view.id.clone();
        let stores = self.stores.clone();
        let text = diagnosis::text(&view.label, diagnosis);
        let url = diagnosis.more_info_url.clone();
        let muted = theme.muted_foreground;
        let foreground = theme.foreground;
        v_flex()
            .mt_2()
            .pt_2()
            .gap_3()
            .border_t_1()
            .border_color(theme.border.opacity(0.5))
            .tw_xs()
            .child(v_flex().gap_0p5().children(hops))
            .child(
                v_flex()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(jsx("What to try")),
                    )
                    .child(v_flex().text_color(theme.muted_foreground).children(steps))
                    .children(url.map(|url| {
                        div()
                            .id("diagnosis-more-info")
                            .text_color(muted)
                            .underline()
                            .cursor_pointer()
                            .hover(move |s| s.text_color(foreground))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(jsx("More info"))
                    })),
            )
            .child(
                v_flex()
                    .font_family(mono)
                    .text_color(theme.muted_foreground)
                    .children(facts),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        kit::outline_button_xs("diagnosis-retry", None, t("Retry now"), true, cx)
                            .on_click(move |_, _, _| stores.retry_environment(&env)),
                    )
                    .child(
                        kit::outline_button_xs("diagnosis-copy", None, jsx("Copy diagnostics"), true, cx)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                            }),
                    ),
            )
            .into_any_element()
    }

    /// `EnvironmentRoutesList`: the routes, preferred first, with their state and address.
    fn render_routes(&self, view: &EnvironmentView, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let routes = view.routes().to_vec();
        let active = view
            .state
            .active_route
            .clone()
            .filter(|_| view.connected());
        let rows = routes.iter().enumerate().map(|(index, route)| {
            let id = route.id().to_owned();
            let label = route_label(route);
            let address = crate::environment::routes::route_address(route);
            let removable = crate::environment::routes::can_remove_route(&routes, route);
            let learned = route.is_learned();
            let in_use = active.as_deref() == Some(id.as_str());
            let refused = view.state.refused_routes.contains(&id);
            let env = view.id.clone();
            let stores = self.stores.clone();
            let order: Vec<String> = routes.iter().map(|r| r.id().to_owned()).collect();
            let up = {
                let (env, stores, order) = (env.clone(), stores.clone(), order.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    if index > 0 {
                        let mut order = order.clone();
                        order.swap(index, index - 1);
                        stores.reorder_routes(&env, &order, cx);
                    }
                }
            };
            let remove_label = label.clone();
            h_flex()
                .gap_2()
                .py_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap_1p5()
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(label.clone())
                                .when(in_use, |d| {
                                    d.child(
                                        div()
                                            .px_1()
                                            .rounded(px(2.))
                                            .bg(super::map::success(cx).opacity(0.12))
                                            .tw_2xs()
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(extra.success_foreground)
                                            .child(t("In use")),
                                    )
                                })
                                .when(refused, |d| {
                                    d.child(
                                        div()
                                            .px_1()
                                            .rounded(px(2.))
                                            .bg(theme.danger.opacity(0.08))
                                            .tw_2xs()
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(extra.error_foreground)
                                            .child(t("Sign-in refused")),
                                    )
                                }),
                        )
                        .children(address.clone().map(|address| {
                            div()
                                .truncate()
                                .tw_2xs()
                                .text_color(theme.muted_foreground)
                                .child(if learned {
                                    format!("{address} · {}", t("found automatically"))
                                } else {
                                    address
                                })
                        }))
                        .when(refused && address.is_some(), |d| {
                            d.child(
                                div().tw_2xs().text_color(theme.muted_foreground).child(
                                    jsx("The host refused this device's sign-in. Pair this address again with Add route."),
                                ),
                            )
                        }),
                )
                .child(
                    kit::ghost_icon_button(
                        SharedString::from(format!("route-reorder-{id}")),
                        Lucide::GripVertical,
                        24.,
                        14.,
                        cx,
                    )
                    .rounded(px(4.))
                    .tooltip(tip(t_with(
                        "Reorder {route}, position {position}",
                        &[("route", &label), ("position", &crate::i18n::number(index + 1))],
                    )))
                    .on_click(up),
                )
                .when(removable, |d| {
                    d.child(
                        kit::ghost_icon_button(
                            SharedString::from(format!("route-remove-{id}")),
                            Lucide::X,
                            24.,
                            12.,
                            cx,
                        )
                        .tooltip(tip(jsx("Remove route")))
                        .on_click(move |_, window, cx| {
                            let (stores, env, id) = (stores.clone(), env.clone(), id.clone());
                            let title = match &address {
                                Some(address) => t_with(
                                    "Remove {route} route?\n{address}",
                                    &[("route", &remove_label), ("address", address)],
                                ),
                                None => t_with("Remove {route} route?", &[("route", &remove_label)]),
                            };
                            let (remove, cancel) = (jsx("Remove"), t("Cancel"));
                            let answer = window.prompt(
                                PromptLevel::Warning,
                                &title,
                                None,
                                &[remove.as_str(), cancel.as_str()],
                                cx,
                            );
                            cx.spawn(async move |cx| {
                                if answer.await == Ok(0) {
                                    cx.update(|cx| stores.remove_route(&env, &id, cx));
                                }
                            })
                            .detach();
                        }),
                    )
                })
        });
        let env = view.id.clone();
        let label = view.label.clone();
        let stores = self.stores.clone();
        v_flex()
            .mt_2()
            .py_2()
            .border_t_1()
            .border_color(theme.border.opacity(0.5))
            .children(rows)
            .child(
                div().ml(px(-6.)).pt_1().child(
                    kit::ghost_button(
                        SharedString::from(format!("environment-add-route-{}", view.id)),
                        Some(Lucide::Plus),
                        12.,
                        t("Add route"),
                        cx,
                    )
                    .on_click(move |_, window, cx| {
                        super::add::open_add_environment(
                            &stores,
                            Some((env.clone(), label.clone())),
                            window,
                            cx,
                        )
                    }),
                ),
            )
            .into_any_element()
    }

    /// `SessionPermissions` in route context.
    fn render_permissions(&self, view: &EnvironmentView, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let body = match (view.connected(), self.sessions.get(&view.id)) {
            (true, Some(Session::Loaded(session)))
                if session.get("authenticated").and_then(Value::as_bool) == Some(true) =>
            {
                let granted = |scope: &str| {
                    let list = |key: &str| {
                        session
                            .get(key)
                            .and_then(Value::as_array)
                            .map(|items| items.iter().any(|s| s.as_str() == Some(scope)))
                    };
                    list("permissions").or_else(|| list("scopes")).unwrap_or(false)
                };
                let rows = SCOPES.iter().map(|(scope, title)| {
                    h_flex()
                        .w(relative(0.5))
                        .pr_6()
                        .pb_2()
                        .justify_between()
                        .gap_3()
                        .child(div().child(t(title)))
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme.muted_foreground)
                                .child(if granted(scope) {
                                    t_ctx("Allowed", "permission state")
                                } else {
                                    t("Not granted")
                                }),
                        )
                });
                v_flex()
                    .gap_3()
                    .py_3()
                    .tw_xs()
                    .child(div().text_color(theme.muted_foreground).child(
                        jsx("These permissions apply to your active route. Other routes may have different permissions."),
                    ))
                    .child(h_flex().flex_wrap().children(rows))
                    .into_any_element()
            }
            (connected, state) => {
                let message = if !connected {
                    "Connect to this environment to view this session’s permissions."
                } else if matches!(state, Some(Session::Loaded(_))) {
                    "This environment did not accept your session. Reconnect to try again."
                } else if matches!(state, Some(Session::Failed)) {
                    "Could not verify your permissions. Retrying automatically."
                } else {
                    "Checking permissions…"
                };
                div()
                    .py_3()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t(message))
                    .into_any_element()
            }
        };
        div()
            .mt_2()
            .border_t_1()
            .border_color(theme.border.opacity(0.5))
            .child(body)
            .into_any_element()
    }

    /// `EmptyRemoteEnvironments`.
    fn render_empty(&self, cloud: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        v_flex()
            .min_h(px(208.))
            .items_center()
            .justify_center()
            .gap_4()
            .p_6()
            .child(
                div()
                    .size(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(theme.muted)
                    .child(
                        lucide(Lucide::ChevronsLeftRightEllipsis)
                            .size(px(16.))
                            .text_color(theme.foreground),
                    ),
            )
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .tw_base()
                            .font_weight(FontWeight::MEDIUM)
                            .child(jsx("No saved remote environments")),
                    )
                    .child(
                        div()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(t(if cloud {
                                "Click “Add environment” to pair another environment, or connect one from T3 Connect."
                            } else {
                                "Click “Add environment” to pair another environment."
                            })),
                    ),
            )
            .into_any_element()
    }

    /// `LoadBalancingSettings`: a folded section with the switch and a preference per machine.
    fn render_load_balancing(&self, views: &[EnvironmentView], cx: &mut Context<Self>) -> Option<AnyElement> {
        let views: Vec<&EnvironmentView> = views
            .iter()
            .filter(|v| v.enabled && v.phase != Phase::Unsupported)
            .collect();
        if views.len() < 2 {
            return None;
        }
        let theme = cx.theme().clone();
        let prefs = &self.stores.prefs.read(cx).prefs;
        let enabled = prefs
            .client
            .get("loadBalancingEnabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let weights = prefs
            .client
            .get("loadBalancingWeights")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let preference = |weight: Option<f64>| match weight {
            None => 50,
            Some(w) if (w - 50.).abs() < f64::EPSILON => 50,
            Some(0.) => 0,
            Some(w) if w < 50. => 25,
            Some(_) => 100,
        };
        let label = |value: i64| match value {
            100 => "Prefer",
            25 => "Less often",
            0 => "Manual only",
            _ => "Normal",
        };
        let summary = if enabled {
            let parts: Vec<String> = views
                .iter()
                .filter_map(|v| {
                    let value = preference(weights.get(v.id.as_str()).and_then(Value::as_f64));
                    (value != 50).then(|| {
                        let source = match value {
                            100 => "{environment} prefer",
                            25 => "{environment} less often",
                            _ => "{environment} manual only",
                        };
                        t_with(source, &[("environment", &v.label)])
                    })
                })
                .collect();
            (!parts.is_empty()).then(|| parts.join(" · "))
        } else {
            Some(t_ctx("Off", "load balancing is turned off"))
        };
        let stores = self.stores.clone();
        let switch = kit::switch(
            "load-balancing",
            enabled,
            true,
            move |checked, _, cx| {
                stores.prefs.update(cx, |prefs, cx| {
                    prefs.update(
                        |p| {
                            p.client
                                .insert("loadBalancingEnabled".into(), Value::Bool(checked));
                        },
                        cx,
                    )
                })
            },
            cx,
        );
        let open = self.load_balancing_open;
        // `FoldedSettingsSection` with its header inside the card.
        let mut rows: Vec<AnyElement> = vec![
            h_flex()
                .flex_wrap()
                .items_center()
                .gap_x_4()
                .px_4()
                .child(
                    h_flex()
                        .id("load-balancing-fold")
                        .min_h(px(44.))
                        .min_w_0()
                        .flex_1()
                        .py_2()
                        .gap_2()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_balancing_open = !this.load_balancing_open;
                            cx.notify();
                        }))
                        .child(
                            lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight })
                                .size(px(16.))
                                .flex_none()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div()
                                .flex_none()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(t("Load balancing")),
                        )
                        .children(summary.map(|summary| {
                            div()
                                .min_w_0()
                                .truncate()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(summary)
                        })),
                )
                .child(h_flex().ml_auto().py(px(6.)).child(switch))
                .into_any_element(),
        ];
        if open {
            rows.push(
                div()
                    .px_4()
                    .py(px(10.))
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(jsx("New threads in shared projects start on the machine with the most free CPU and memory, weighted by each machine's preference."))
                    .into_any_element(),
            );
            for view in views {
                let value = preference(weights.get(view.id.as_str()).and_then(Value::as_f64));
                let choices = vec![
                    kit::choice("100", t("Prefer")),
                    kit::choice("50", t_ctx("Normal", "load balancing preference")),
                    kit::choice("25", t("Less often")),
                    kit::choice("0", t("Manual only")),
                ];
                let stores = self.stores.clone();
                let env = view.id.clone();
                let select = kit::select(
                    SharedString::from(format!("load-preference-{}", view.id)),
                    choices,
                    SharedString::from(value.to_string()),
                    move |picked: SharedString, _, cx: &mut App| {
                        let weight: i64 = picked.parse().unwrap_or(50);
                        let env = env.clone();
                        stores.prefs.update(cx, |prefs, cx| {
                            prefs.update(
                                |p| {
                                    let weights = p
                                        .client
                                        .entry("loadBalancingWeights")
                                        .or_insert_with(|| serde_json::json!({}));
                                    if let Some(map) = weights.as_object_mut() {
                                        map.insert(env.as_str().to_owned(), weight.into());
                                    }
                                },
                                cx,
                            )
                        })
                    },
                )
                .xs()
                .width(128.)
                .enabled(enabled);
                let _ = label;
                rows.push(
                    environment_row(view.machine_icon(), view.label.clone(), false, cx)
                        .subtitle(div().child(transport_label(view)).into_any_element())
                        .controls(vec![select.into_any_element()])
                        .into_any_element(),
                );
            }
        }
        Some(kit::group(rows, cx).into_any_element())
    }
}

impl Render for EnvironmentsPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let views = self.stores.environment_views(cx);
        let room_for_map = window.viewport_size().width >= px(768.);
        let shown = if room_for_map {
            self.picked.unwrap_or(Shown::Map)
        } else {
            Shown::List
        };
        let stores = self.stores.clone();
        let add = kit::ghost_button("add-environment", Some(Lucide::Plus), 12., t("Add environment"), cx)
            .tooltip(tip(t("Add environment")))
            .on_click(move |_, window, cx| {
                super::add::open_add_environment(&stores, None, window, cx)
            });
        let mut environments = kit::section(t("Environments"))
            .header_action(add)
            .when(room_for_map, |s| s.title_action(self.render_toggle(shown, cx)));
        match shown {
            Shown::Map => {
                environments = environments.children(self.render_map(&views, window, cx));
            }
            Shown::List => {
                let saved: Vec<&EnvironmentView> =
                    views.iter().filter(|v| v.saved.is_some()).collect();
                let nothing_saved = saved.is_empty();
                for view in saved {
                    environments = environments.child(self.render_saved_row(view, false, cx));
                }
                environments = environments.children(self.render_cloud_rows(&views, None, nothing_saved, cx));
            }
        }
        let linked = if shown == Shown::List {
            self.render_linked(&views, cx)
        } else {
            Vec::new()
        };
        v_flex()
            .gap_8()
            .child(kit::section(t("This app")).child(self.render_local(cx)))
            .child(environments)
            .children(linked)
            .children(self.render_load_balancing(&views, cx))
            .children(self.render_pull_request_routing(&views, cx))
    }
}

/// `EnvironmentRow`: the machine icon, its name and subtitle, the controls, and what unfolds.
pub(super) struct Row {
    icon: Lucide,
    label: String,
    dimmed: bool,
    subtitle: Option<AnyElement>,
    below: Option<AnyElement>,
    controls: Vec<AnyElement>,
    detail: Vec<AnyElement>,
    muted: Hsla,
    foreground: Hsla,
}

pub(super) fn environment_row(icon: Lucide, label: String, dimmed: bool, cx: &App) -> Row {
    let theme = cx.theme();
    Row {
        icon,
        label,
        dimmed,
        subtitle: None,
        below: None,
        controls: Vec::new(),
        detail: Vec::new(),
        muted: theme.muted_foreground,
        foreground: theme.foreground,
    }
}

impl Row {
    pub(super) fn subtitle(mut self, subtitle: AnyElement) -> Self {
        self.subtitle = Some(subtitle);
        self
    }

    pub(super) fn below(mut self, below: Option<AnyElement>) -> Self {
        self.below = below;
        self
    }

    pub(super) fn controls(mut self, controls: Vec<AnyElement>) -> Self {
        self.controls = controls;
        self
    }

    pub(super) fn detail(mut self, detail: Vec<AnyElement>) -> Self {
        self.detail = detail;
        self
    }
}

impl IntoElement for Row {
    type Element = Div;

    fn into_element(self) -> Self::Element {
        let dim = |d: Div| if self.dimmed { d.opacity(0.6) } else { d };
        v_flex()
            .px_4()
            .py(px(10.))
            .child(
                h_flex()
                    .gap_3()
                    .child(dim(div().flex_none().child(
                        lucide(self.icon).size(px(16.)).text_color(self.muted),
                    )))
                    .child(dim(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(self.foreground)
                                    .child(self.label),
                            )
                            .children(self.subtitle.map(|s| {
                                div().min_w_0().tw_xs().text_color(self.muted).child(s)
                            }))
                            .children(self.below),
                    ))
                    .child(h_flex().flex_none().gap_1().children(self.controls)),
            )
            .when(!self.detail.is_empty(), |d| {
                d.child(div().pl(px(28.)).min_w_0().children(self.detail))
            })
    }
}

/// The remove confirmation: a T3 Connect environment's says what stays on the account
/// (`RemoveT3ConnectEnvironmentDialog`); any other's offers switching it off instead.
fn confirm_remove(stores: &Stores, env: &EnvId, label: &str, window: &mut Window, cx: &mut App) {
    let relay = stores
        .environments
        .read(cx)
        .catalog
        .get(env.as_str())
        .is_some_and(|saved| saved.relay_managed());
    if relay && crate::environment::cloud::available() {
        super::connect::RemoveDialog::open(stores, env, label, window, cx);
        return;
    }
    let (stores, env) = (stores.clone(), env.clone());
    let message = t_with(
        "Remove {environment} from this device?\nThis forgets its pairing, credentials, and cached threads here. Switch it off instead to keep it saved.",
        &[("environment", label)],
    );
    let (title, description) = message.split_once('\n').unwrap_or((&message, ""));
    super::connect::open_confirm(
        dialog::Confirm {
            title: title.to_owned().into(),
            description: (!description.is_empty()).then(|| description.to_owned().into()),
            destructive: true,
            on_confirm: std::rc::Rc::new(move |_, cx| stores.remove_environment(&env, cx)),
        },
        window,
        cx,
    );
}

/// The local environment's `AlertDialog`: turning it off or on restarts the app.
struct LocalConfirm {
    stores: Stores,
    enabled: bool,
    updating: bool,
    focus: FocusHandle,
}

impl LocalConfirm {
    fn open(stores: &Stores, enabled: bool, window: &mut Window, cx: &mut App) {
        let dialog = cx.new(|cx| Self {
            stores: stores.clone(),
            enabled,
            updating: false,
            focus: cx.focus_handle(),
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }
}

impl Render for LocalConfirm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, description, confirm) = if self.enabled {
            (
                "Turn off local environment?",
                "T3 Code will restart without running a server on this computer. Any agents and terminals running here will stop, and other devices will no longer be able to connect to this computer. Your projects, history, and remote environments are unaffected.",
                "Restart and turn off",
            )
        } else {
            (
                "Turn on local environment?",
                "T3 Code will restart and start running a server on this computer again.",
                "Restart and turn on",
            )
        };
        let updating = self.updating;
        dialog::overlay("local-environment-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !this.updating {
                    cx.stop_propagation();
                    overlay::close(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                if !this.updating {
                    overlay::close(window, cx);
                }
            }))
            .child(
                dialog::popup("local-environment-popup", 512., cx)
                    .child(dialog::header(t(title), Some(t(description).into()), cx))
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button_with(
                                    "local-environment-cancel",
                                    None,
                                    t("Cancel"),
                                    Variant::Outline,
                                    !updating,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if !this.updating {
                                        overlay::close(window, cx);
                                    }
                                })),
                            )
                            .child(
                                dialog::button_with(
                                    "local-environment-confirm",
                                    None,
                                    t(if updating { "Restarting…" } else { confirm }),
                                    if self.enabled {
                                        Variant::Destructive
                                    } else {
                                        Variant::Primary
                                    },
                                    !updating,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.updating {
                                        return;
                                    }
                                    this.updating = true;
                                    cx.notify();
                                    let enabled = this.enabled;
                                    this.stores.set_local_environment_enabled(!enabled, cx);
                                })),
                            ),
                    ),
            )
    }
}

/// `RenameEnvironmentDialog`.
struct RenameDialog {
    stores: Stores,
    env: EnvId,
    input: Entity<gpui_kit::component::input::InputState>,
    focus: FocusHandle,
}

impl RenameDialog {
    fn open(stores: &Stores, env: &EnvId, label: &str, window: &mut Window, cx: &mut App) {
        let label = label.to_owned();
        let dialog = cx.new(|cx| {
            let input = cx.new(|cx| {
                gpui_kit::component::input::InputState::new(window, cx).default_value(label)
            });
            Self {
                stores: stores.clone(),
                env: env.clone(),
                input,
                focus: cx.focus_handle(),
            }
        });
        let focus = dialog.read(cx).input.read(cx).focus_handle(cx);
        overlay::open(dialog.into(), &focus, window, cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.input.read(cx).value().to_string();
        if label.trim().is_empty() {
            return;
        }
        self.stores.rename_environment(&self.env, &label, cx);
        overlay::close(window, cx);
    }
}

impl Render for RenameDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dialog::overlay("rename-environment-dialog", cx)
            .track_focus(&self.focus)
            .capture_action(cx.listener(
                |_, _: &gpui_kit::component::input::Escape, window, cx| {
                    cx.stop_propagation();
                    overlay::close(window, cx);
                },
            ))
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::Enter, window, cx| {
                    cx.stop_propagation();
                    this.save(window, cx);
                },
            ))
            .on_click(|_, window, cx| overlay::close(window, cx))
            .child(
                dialog::popup("rename-environment-popup", 448., cx)
                    .child(dialog::header(jsx("Rename environment"), Some("Only this device sees the new name.".into()), cx))
                    .child(div().px_6().pb_4().child(kit::input_field(&self.input, 396., false, cx)))
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button("rename-cancel", None, jsx("Cancel"), Variant::Outline, cx)
                                    .on_click(|_, window, cx| overlay::close(window, cx)),
                            )
                            .child(
                                dialog::button("rename-save", None, t("Save"), Variant::Primary, cx)
                                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{EnvironmentView, diagnosis_of, status_text, status_title, transport_label};
    use crate::environment::EnvId;
    use crate::environment::catalog::{SavedEnvironment, SavedRoute};
    use crate::environment::{Failure, Reason, SupervisorPhase, SupervisorState};

    fn view(phase: SupervisorPhase, failure: Option<Failure>, routes: Vec<SavedRoute>) -> EnvironmentView {
        let state = SupervisorState {
            phase,
            attempt: 2,
            last_failure: failure,
            active_route: Some("b".into()),
            ..Default::default()
        };
        EnvironmentView {
            id: EnvId::new("box"),
            label: "Box".into(),
            saved: Some(SavedEnvironment {
                environment_id: "box".into(),
                label: "Box".into(),
                routes,
                enabled: true,
                descriptor: None,
            }),
            enabled: true,
            phase: state.phase(),
            state,
            environment: None,
            machine: "server",
            relay_health: None,
        }
    }

    fn bearer(id: &str, url: &str) -> SavedRoute {
        SavedRoute::bearer(id.into(), url.into(), url.into(), "t".into())
    }

    #[test]
    fn rows_say_how_and_how_well_they_connect() {
        let one = view(SupervisorPhase::Connected, None, vec![bearer("a", "http://192.168.1.2:3773/")]);
        assert_eq!(transport_label(&one), "http://192.168.1.2:3773/");
        assert_eq!(status_text(&one), ("Connected".into(), false));
        let two = view(
            SupervisorPhase::Connected,
            None,
            vec![bearer("a", "http://192.168.1.2/"), bearer("b", "https://box.x.ts.net/")],
        );
        assert_eq!(transport_label(&two), "via Tailscale HTTPS");
        let failing = view(
            SupervisorPhase::Backoff,
            Some(Failure::transient(Reason::Network, "refused")),
            vec![bearer("a", "http://192.168.1.2/")],
        );
        assert_eq!(status_text(&failing), ("Reconnecting: refused".into(), true));
        assert_eq!(status_title(&failing), "Failed to connect. Reconnecting...");
        assert!(diagnosis_of(&failing).is_some());
        assert!(diagnosis_of(&one).is_none());
    }
}
