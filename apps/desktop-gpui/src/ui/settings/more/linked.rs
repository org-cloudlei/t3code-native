//! Linked environments (`LinkedEnvironmentsSettings.tsx`, `LinkMachineSelect.tsx`,
//! `LinkAccessPicker.tsx`): the machines an environment's agents may work on, and linking
//! another with a pairing code, minted on that machine when this client may.

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::super::kit;
use super::environments::EnvironmentsPane;
use crate::environment::EnvId;
use crate::environment::store::EnvironmentView;
use crate::model::requests::{ACCESS_LEVELS, access_label};
use crate::model::toast::Toast;
use crate::state::Stores;
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// `ANOTHER_ADDRESS`.
const ANOTHER_ADDRESS: &str = "another-address";
/// `EXPIRY_WARNING_DAYS`.
const EXPIRY_WARNING_DAYS: i64 = 5;
/// `PEER_PAIRING_CODE_LABEL`.
const PEER_PAIRING_CODE_LABEL: &str = "T3 Code link";

/// One environment's `peerLinks.list`.
#[derive(Clone)]
pub(super) enum PeerLinks {
    Loading,
    Failed(String),
    Loaded(Vec<Value>),
}

/// `PeerLinkHealth`.
#[derive(Clone, Debug, PartialEq)]
pub enum Health {
    Expired,
    Unreachable(Option<String>),
    Failing(String),
    Reachable { expires_in_days: Option<i64> },
}

fn millis(iso: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso?).ok().map(|at| at.timestamp_millis())
}

/// `peerLinkHealth`.
pub fn health(link: &Value, now_ms: i64) -> Health {
    let status = link.get("status").and_then(Value::as_str);
    let expires = millis(link.get("expiresAt").and_then(Value::as_str));
    let last_error = link.get("lastError").and_then(Value::as_str).map(str::to_owned);
    if status == Some("expired") || expires.is_some_and(|at| at <= now_ms) {
        return Health::Expired;
    }
    if status == Some("unreachable") {
        return Health::Unreachable(last_error);
    }
    if let Some(error) = last_error {
        return Health::Failing(error);
    }
    let days = expires.map(|at| ((at - now_ms) as f64 / 86_400_000.).ceil() as i64);
    Health::Reachable {
        expires_in_days: days.filter(|d| *d <= EXPIRY_WARNING_DAYS),
    }
}

/// `peerLinkStatusText`.
pub fn status_text(health: &Health) -> String {
    match health {
        Health::Expired => t("Expired. Link it again with a new pairing code."),
        Health::Unreachable(detail) => detail.clone().unwrap_or_else(|| t("Not answering right now.")),
        Health::Failing(detail) => detail.clone(),
        Health::Reachable { expires_in_days: Some(days) } => t_with(
            "{days, plural, one {Expires in {days} day. Link it again to renew.} other {Expires in {days} days. Link it again to renew.}}",
            &[("days", &crate::i18n::number(days))],
        ),
        Health::Reachable { expires_in_days: None } => t("Reachable"),
    }
}

fn access_icon(access: &str) -> Lucide {
    match access {
        "read-only" => Lucide::Eye,
        "approval-required" => Lucide::Lock,
        "auto-accept-edits" => Lucide::PenLine,
        "auto" => Lucide::ShieldCheck,
        _ => Lucide::ShieldOff,
    }
}

/// `offersLinkedEnvironments`.
pub(super) fn offers_links(config: &crate::model::config::ServerConfig) -> bool {
    config.raw.pointer("/environment/capabilities/peerLinks").and_then(Value::as_bool) == Some(true)
        && config.settings.get("linkedEnvironmentsEnabled").and_then(Value::as_bool) == Some(true)
}

fn is_loopback_url(url: &str) -> bool {
    crate::environment::routes::hostname(url).is_some_and(|host| crate::environment::routes::is_loopback_host(&host))
}

/// `LinkableMachine`.
#[derive(Clone, Debug)]
pub(super) struct Machine {
    pub env: EnvId,
    pub label: String,
    pub icon: Lucide,
    pub connected: bool,
    pub connect_only: bool,
    pub linked: bool,
    pub urls: Vec<String>,
}

/// `linkableMachines`: the user's other machines, with the addresses another machine can reach
/// them at, then those only on their T3 Connect account.
pub(super) fn linkable_machines(stores: &Stores, source: &EnvId, links: &[Value], views: &[EnvironmentView], cx: &App) -> Vec<Machine> {
    let linked: Vec<&str> = links
        .iter()
        .filter(|l| l.get("status").and_then(Value::as_str) != Some("expired"))
        .filter_map(|l| l.get("environmentId").and_then(Value::as_str))
        .collect();
    let store = stores.environments.read(cx);
    let discovery = &store.cloud.discovery;
    let id_of = |view: &EnvironmentView| -> String {
        if view.is_primary() {
            store.primary_id.clone().unwrap_or_default()
        } else {
            view.id.as_str().to_owned()
        }
    };
    let mut machines: Vec<Machine> = views
        .iter()
        .filter(|view| &view.id != source)
        .map(|view| {
            let id = id_of(view);
            let config = stores.config_for(&view.id, cx);
            let reported: Vec<String> = config
                .read(cx)
                .config
                .raw
                .get("directEndpoints")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|e| e.get("httpBaseUrl").and_then(Value::as_str).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let routes = view.routes().iter().filter_map(|r| r.http_base_url().map(str::to_owned));
            let connect = discovery.get(&id).map(|d| d.environment.http_base_url.clone());
            let mut urls: Vec<String> = Vec::new();
            for url in reported.into_iter().chain(routes).chain(connect) {
                if !urls.contains(&url) && !is_loopback_url(&url) {
                    urls.push(url);
                }
            }
            Machine {
                env: view.id.clone(),
                label: view.label.clone(),
                icon: view.machine_icon(),
                connected: view.connected(),
                connect_only: false,
                linked: linked.contains(&id.as_str()),
                urls,
            }
        })
        .collect();
    let saved: Vec<String> = views.iter().map(id_of).collect();
    let source_id = views.iter().find(|v| &v.id == source).map(id_of).unwrap_or_default();
    for discovered in &discovery.environments {
        let id = &discovered.environment.environment_id;
        if *id == source_id || saved.contains(id) {
            continue;
        }
        let url = discovered.environment.http_base_url.clone();
        machines.push(Machine {
            env: EnvId::new(id),
            label: discovered.environment.label.clone(),
            icon: crate::environment::machine_icon(crate::environment::machine_kind(
                discovered.status.as_ref().and_then(|s| s.descriptor.as_ref()),
                None,
            )),
            connected: false,
            connect_only: true,
            linked: linked.contains(&id.as_str()),
            urls: if is_loopback_url(&url) { Vec::new() } else { vec![url] },
        });
    }
    machines
}

impl EnvironmentsPane {
    /// Asks each host for its links once; a link or forget asks again.
    pub(super) fn load_peer_links(&mut self, hosts: &[EnvId], cx: &mut Context<Self>) {
        for env in hosts {
            if self.peer_links.contains_key(env) {
                continue;
            }
            self.refresh_peer_links(env, cx);
        }
    }

    pub(super) fn refresh_peer_links(&mut self, env: &EnvId, cx: &mut Context<Self>) {
        self.peer_links.insert(env.clone(), PeerLinks::Loading);
        let reply = self.stores.client.on(env).call_with_reply("peerLinks.list", json!({}));
        let env = env.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                let state = match result {
                    Ok(value) => PeerLinks::Loaded(value.get("links").and_then(Value::as_array).cloned().unwrap_or_default()),
                    Err(error) => PeerLinks::Failed(error),
                };
                this.peer_links.insert(env, state);
                cx.notify();
            });
        })
        .detach();
    }

    /// The hosts whose links the list shows (`usePeerLinkHosts`).
    pub(super) fn peer_link_hosts<'a>(&self, views: &'a [EnvironmentView], cx: &App) -> Vec<&'a EnvironmentView> {
        views
            .iter()
            .filter(|view| view.connected() && offers_links(&self.stores.config_for(&view.id, cx).read(cx).config))
            .collect()
    }

    /// `LinkedEnvironmentsSettings` for each host.
    pub(super) fn render_linked(&mut self, views: &[EnvironmentView], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hosts: Vec<EnvId> = self.peer_link_hosts(views, cx).iter().map(|v| v.id.clone()).collect();
        self.load_peer_links(&hosts, cx);
        let several = hosts.len() > 1;
        let theme = cx.theme().clone();
        let now = chrono::Utc::now().timestamp_millis();
        hosts
            .iter()
            .filter_map(|env| views.iter().find(|v| &v.id == env))
            .map(|host| {
                let env = host.id.clone();
                let title = if several {
                    format!("{} · {}", t("Linked environments"), host.label)
                } else {
                    t("Linked environments")
                };
                let stores = self.stores.clone();
                let pane = cx.entity().downgrade();
                let link = super::super::panes::xs_button(
                    SharedString::from(format!("link-environment-{env}")),
                    Some(Lucide::Plus),
                    t_ctx("Link", "verb, links an environment"),
                    Variant::Primary,
                    true,
                    cx,
                )
                .on_click({
                        let env = env.clone();
                        move |_, window, cx| LinkDialog::open(&stores, pane.clone(), &env, window, cx)
                    });
                let rows: Vec<AnyElement> = match self.peer_links.get(&env).cloned() {
                    None | Some(PeerLinks::Loading) => vec![kit::row("linked-loading", t("Loading linked environments…")).into_any_element()],
                    Some(PeerLinks::Failed(error)) => vec![
                        kit::row("linked-error", t("Could not load linked environments")).desc(error).into_any_element(),
                    ],
                    Some(PeerLinks::Loaded(links)) if links.is_empty() => vec![
                        kit::row("linked-empty", t("No linked environments"))
                            .desc(t("Link another machine running T3 Code, such as a VPS, so agents here can launch and drive threads there."))
                            .into_any_element(),
                    ],
                    Some(PeerLinks::Loaded(links)) => links
                        .iter()
                        .map(|link| self.render_link_row(&env, link, now, &theme, cx))
                        .collect(),
                };
                kit::section(title).header_action(link).children(rows).into_any_element()
            })
            .collect()
    }

    fn render_link_row(&self, host: &EnvId, link: &Value, now: i64, theme: &gpui_kit::component::Theme, cx: &mut Context<Self>) -> AnyElement {
        let health = health(link, now);
        let status = status_text(&health);
        let label = link.get("label").and_then(Value::as_str).unwrap_or_default().to_owned();
        let target = link.get("environmentId").and_then(Value::as_str).unwrap_or_default().to_owned();
        let access = link.get("access").and_then(Value::as_str).unwrap_or("approval-required");
        let urls = link
            .get("urls")
            .and_then(Value::as_array)
            .map(|u| u.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        let extra = crate::theme::extra(cx);
        let dot = match &health {
            Health::Reachable { expires_in_days: None } => super::map::success(cx),
            Health::Reachable { .. } => extra.warning,
            Health::Expired | Health::Failing(_) => theme.danger,
            Health::Unreachable(_) => theme.muted_foreground.opacity(0.3),
        };
        let busy = self.forgetting.as_deref() == Some(target.as_str());
        let host = host.clone();
        h_flex()
            .px_4()
            .py_3()
            .gap_3()
            .justify_between()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .min_h(px(20.))
                            .gap_1p5()
                            .child(
                                div()
                                    .id(SharedString::from(format!("link-dot-{target}")))
                                    .size(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(tip(status.clone()))
                                    .child(div().size(px(8.)).rounded_full().bg(dot)),
                            )
                            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(label.clone())),
                    )
                    .child(
                        div()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} · {status}", access_label(access).0)),
                    )
                    .child(div().truncate().tw_xs().text_color(theme.muted_foreground.opacity(0.8)).child(urls)),
            )
            .child(
                dialog::button_with(
                    SharedString::from(format!("forget-link-{target}")),
                    None,
                    t(if busy { "Forgetting…" } else { "Forget" }),
                    Variant::DestructiveOutline,
                    !busy,
                    cx,
                )
                .h(px(24.))
                .px(px(7.))
                .tw_xs()
                .when(!busy, |b| {
                    b.on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_forget(&host, &target, &label, window, cx)
                    }))
                }),
            )
            .into_any_element()
    }

    /// `useForgetPeerLink`: forgets the link after the user confirms.
    fn confirm_forget(&mut self, host: &EnvId, target: &str, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let pane = cx.entity().downgrade();
        let (host, target, label) = (host.clone(), target.to_owned(), label.to_owned());
        super::connect::open_confirm(
            dialog::Confirm {
                title: t_with(
                    "Forget {label}? Agents here stop working there, and their session on {label} ends too if it answers.",
                    &[("label", &label)],
                )
                .into(),
                description: None,
                destructive: true,
                on_confirm: std::rc::Rc::new(move |_, cx| {
                    let _ = pane.update(cx, |this, cx| this.forget(&host, &target, &label, cx));
                }),
            },
            window,
            cx,
        );
    }

    fn forget(&mut self, host: &EnvId, target: &str, label: &str, cx: &mut Context<Self>) {
        self.forgetting = Some(target.to_owned());
        cx.notify();
        let reply = self
            .stores
            .client
            .on(host)
            .call_with_reply("peerLinks.unlink", json!({ "environmentId": target }));
        let (host, label) = (host.clone(), label.to_owned());
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.forgetting = None;
                match result {
                    Ok(value) => {
                        let removed = value.get("removed").and_then(Value::as_bool) == Some(true);
                        if removed && value.get("endedThere").and_then(Value::as_bool) != Some(true) {
                            this.stores.show_toast(
                                Toast::warning(t_with("{label} did not answer", &[("label", &label)])).description(t_with(
                                    "Revoke \"T3 Code · …\" in {label}''s Sharing & access to end the session there too.",
                                    &[("label", &label)],
                                )),
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        this.stores
                            .show_toast(Toast::error(t("Could not forget the link")).description(error), cx);
                    }
                }
                this.refresh_peer_links(&host, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

/// `LinkEnvironmentDialog`: one link flow. When this client is connected to the picked machine
/// and may create pairing links there, it mints the code itself; otherwise it asks for one.
pub(super) struct LinkDialog {
    stores: Stores,
    pane: WeakEntity<EnvironmentsPane>,
    source: EnvId,
    source_label: String,
    machines: Vec<Machine>,
    choice: Option<String>,
    address: Entity<InputState>,
    code: Entity<InputState>,
    access: String,
    busy: bool,
    /// Whether this client's session on a machine may create pairing links there.
    may_mint: std::collections::HashMap<EnvId, bool>,
    mint_failed: Vec<EnvId>,
    /// Whether the code field's placeholder names a saved machine, so it is set only on change.
    code_for_machine: Option<bool>,
    /// The locale `code`'s placeholder was set in.
    code_locale: &'static str,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl LinkDialog {
    pub(super) fn open(stores: &Stores, pane: WeakEntity<EnvironmentsPane>, source: &EnvId, window: &mut Window, cx: &mut App) {
        let views = stores.environment_views(cx);
        let links = match pane.upgrade().and_then(|p| p.read(cx).peer_links.get(source).cloned()) {
            Some(PeerLinks::Loaded(links)) => links,
            _ => Vec::new(),
        };
        let machines = linkable_machines(stores, source, &links, &views, cx);
        let source_label = views
            .iter()
            .find(|v| &v.id == source)
            .map(|v| v.label.clone())
            .unwrap_or_default();
        let dialog = cx.new(|cx| {
            let address = cx.new(|cx| InputState::new(window, cx).placeholder("https://box.example.ts.net"));
            let code = cx.new(|cx| InputState::new(window, cx));
            let subscriptions = [&address, &code]
                .into_iter()
                .map(|input| {
                    cx.subscribe_in(input, window, |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter { .. } => this.submit(window, cx),
                        InputEvent::Change => {
                            if this.choice.is_none() && this.machines.is_empty() {
                                this.choice = Some(ANOTHER_ADDRESS.into());
                            }
                            cx.notify()
                        }
                        _ => {}
                    })
                })
                .collect();
            Self {
                stores: stores.clone(),
                pane,
                source: source.clone(),
                source_label,
                machines,
                choice: None,
                address,
                code,
                access: "approval-required".into(),
                busy: false,
                may_mint: Default::default(),
                mint_failed: Vec::new(),
                code_for_machine: None,
                code_locale: "",
                focus: cx.focus_handle(),
                _subscriptions: subscriptions,
            }
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }

    fn selected(&self) -> Option<&str> {
        self.choice
            .as_deref()
            .or(self.machines.is_empty().then_some(ANOTHER_ADDRESS))
    }

    fn machine(&self) -> Option<&Machine> {
        let selected = self.selected()?;
        self.machines.iter().find(|m| m.env.as_str() == selected)
    }

    fn needs_address(&self) -> bool {
        self.selected().is_some() && self.machine().is_none_or(|m| m.urls.is_empty())
    }

    /// This client mints a code there when connected with a session that may create pairing
    /// links, and only for its own addresses of it.
    fn can_mint(&self, cx: &App) -> bool {
        let Some(machine) = self.machine() else { return false };
        let supports = self
            .stores
            .config_for(&machine.env, cx)
            .read(cx)
            .config
            .raw
            .pointer("/environment/capabilities/peerLinkPairingCodes")
            .and_then(Value::as_bool)
            == Some(true);
        !self.needs_address()
            && machine.connected
            && supports
            && self.may_mint.get(&machine.env) == Some(&true)
            && !self.mint_failed.contains(&machine.env)
    }

    fn ready(&self, cx: &App) -> bool {
        self.selected().is_some()
            && (!self.needs_address() || !self.address.read(cx).value().trim().is_empty())
            && (self.can_mint(cx) || !self.code.read(cx).value().trim().is_empty())
    }

    fn pick(&mut self, choice: String, cx: &mut Context<Self>) {
        self.choice = Some(choice);
        if let Some(machine) = self.machine().filter(|m| m.connected).cloned()
            && !self.may_mint.contains_key(&machine.env)
        {
            let reply = self.stores.client.on(&machine.env).http("GET", "/api/auth/session", None);
            cx.spawn(async move |this, cx| {
                let session = reply.recv().await.ok().and_then(Result::ok);
                let may = session.as_ref().is_some_and(|s| {
                    ["permissions", "scopes"].iter().any(|key| {
                        s.get(*key)
                            .and_then(Value::as_array)
                            .is_some_and(|scopes| scopes.iter().any(|v| v == "access:write"))
                    })
                });
                let _ = this.update(cx, |this, cx| {
                    this.may_mint.insert(machine.env.clone(), may);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy {
            overlay::close(window, cx);
        }
    }

    fn submit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.ready(cx) {
            return;
        }
        let machine = self.machine().cloned();
        let typed = self.address.read(cx).value().trim().to_owned();
        let urls: Vec<String> = match &machine {
            Some(machine) if !self.needs_address() => machine.urls.clone(),
            _ => vec![typed],
        };
        let Some((url, alternate)) = urls.split_first().map(|(u, rest)| (u.clone(), rest.to_vec())) else {
            return;
        };
        let mint_on = self.can_mint(cx).then(|| machine.clone()).flatten();
        let pasted = self.code.read(cx).value().trim().to_owned();
        let access = self.access.clone();
        let primary_id = self.stores.environments.read(cx).primary_id.clone().unwrap_or_default();
        // A typed address links alone: only this app's own addresses name a machine.
        let expected: Option<(String, String)> = machine.clone().filter(|_| !self.needs_address()).map(|m| {
            let id = if m.env.is_primary() { primary_id.clone() } else { m.env.as_str().to_owned() };
            (id, m.label)
        });
        let stores = self.stores.clone();
        let source = self.source.clone();
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let code = match &mint_on {
                Some(machine) => {
                    let reply = stores.client.on(&machine.env).http(
                        "POST",
                        "/api/auth/pairing-token",
                        Some(json!({ "label": PEER_PAIRING_CODE_LABEL, "access": access, "purpose": "peer-link" })),
                    );
                    match reply.recv().await.unwrap_or_else(|_| Err("Not connected".into())) {
                        Ok(minted) if minted.get("purpose").and_then(Value::as_str) == Some("peer-link") => {
                            minted.get("credential").and_then(Value::as_str).map(str::to_owned)
                        }
                        _ => None,
                    }
                }
                None => Some(pasted),
            };
            let Some(code) = code else {
                let _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    if let Some(machine) = mint_on {
                        this.mint_failed.push(machine.env);
                    }
                    stores.show_toast(
                        Toast::error(t("Could not link the environment"))
                            .description("Could not get a pairing code from there. Paste a code from there instead."),
                        cx,
                    );
                    cx.notify();
                });
                return;
            };
            let mut input = json!({ "url": url, "pairingCode": code, "access": access });
            if !alternate.is_empty() {
                input["alternateUrls"] = json!(alternate);
            }
            if let Some((id, label)) = &expected {
                input["expectedEnvironmentId"] = json!(id);
                input["expectedLabel"] = json!(label);
            }
            let reply = stores.client.on(&source).call_with_reply("peerLinks.link", input);
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(value) => {
                        let label = value.get("label").and_then(Value::as_str).unwrap_or_default();
                        stores.show_toast(Toast::success(t_with("Linked {label}", &[("label", label)])), cx);
                        let _ = this.pane.update(cx, |pane, cx| pane.refresh_peer_links(&source, cx));
                        if let Some(window) = cx.active_window() {
                            let _ = window.update(cx, |_, window, cx| overlay::close(window, cx));
                        }
                    }
                    Err(error) => {
                        stores.show_toast(Toast::error(t("Could not link the environment")).description(error), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for LinkDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.busy;
        let machine = self.machine().cloned();
        let selected = self.selected().map(str::to_owned);
        let can_mint = self.can_mint(cx);
        let needs_address = self.needs_address();
        let title = match &machine {
            None => t_with("Link {label} to another machine", &[("label", &self.source_label)]),
            Some(machine) => t_with(
                "Link {source} to {target}",
                &[("source", &self.source_label), ("target", &machine.label)],
            ),
        };
        let label = |text: String| {
            div()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(text)
        };
        let mut body = v_flex().gap_4();
        if !self.machines.is_empty() {
            let mut choices: Vec<kit::Choice> = self
                .machines
                .iter()
                .map(|m| {
                    let badge = if m.linked {
                        Some(jsx("Linked"))
                    } else if m.connected {
                        None
                    } else if m.connect_only {
                        Some("T3 Connect".to_owned())
                    } else {
                        Some(t("Not connected"))
                    };
                    let choice = kit::choice(m.env.as_str().to_owned(), m.label.clone()).icon(m.icon);
                    match badge {
                        Some(badge) => choice.hint(badge),
                        None => choice,
                    }
                })
                .collect();
            choices.push(kit::choice(ANOTHER_ADDRESS, t("Another address…")));
            let trigger = match (&machine, selected.as_deref()) {
                (Some(m), _) => m.label.clone(),
                (None, Some(ANOTHER_ADDRESS)) => t("Another address…"),
                _ => t("Choose a machine"),
            };
            let dialog = cx.entity().downgrade();
            body = body.child(
                v_flex().gap(px(6.)).child(label(jsx("Machine"))).child(
                    kit::select(
                        "link-machine",
                        choices,
                        selected.clone().unwrap_or_default(),
                        move |value, _, cx| {
                            let _ = dialog.update(cx, |this, cx| this.pick(value.to_string(), cx));
                        },
                    )
                    .label(trigger)
                    .width(398.)
                    .enabled(!busy),
                ),
            );
        }
        if machine.as_ref().is_some_and(|m| m.linked) {
            body = body.child(
                div()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(jsx("Already linked. Linking again renews it with the access you pick.")),
            );
        }
        if needs_address {
            let mut field = v_flex()
                .gap(px(6.))
                .child(label(jsx("Address")))
                .child(kit::input_field(&self.address, 396., false, cx).w_full());
            if let Some(machine) = &machine {
                field = field.child(div().tw_xs().text_color(theme.muted_foreground).child(crate::i18n::t_text(
                    "This app has no address for {1} that another machine can reach. Enter its https or Tailscale address.",
                    &[&machine.label],
                    None,
                )));
            }
            body = body.child(field);
            let typed = self.address.read(cx).value().trim().to_owned();
            if !typed.is_empty() {
                body = body.child(
                    v_flex()
                        .gap_1()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(crate::theme::extra(cx).warning.opacity(0.32))
                        .bg(crate::theme::extra(cx).warning.opacity(0.04))
                        .px_3()
                        .py_2()
                        .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(jsx("Check this address")))
                        .child(div().tw_sm().text_color(theme.muted_foreground).child(
                            jsx("This app cannot confirm it is one of your machines. The pairing code you paste is sent there."),
                        ))
                        .child(
                            div()
                                .tw_sm()
                                .text_color(theme.muted_foreground)
                                .child(crate::model::requests::link_destination(&typed)),
                        ),
                );
            }
        }
        if selected.is_some() && !can_mint {
            let for_machine = machine.is_some();
            if self.code_for_machine != Some(for_machine) || self.code_locale != crate::i18n::locale() {
                self.code_locale = crate::i18n::locale();
                self.code_for_machine = Some(for_machine);
                self.code.update(cx, |state, cx| {
                    let placeholder = t(if for_machine {
                        "Paste the code"
                    } else {
                        "From Sharing & access there, or t3 pair"
                    });
                    state.set_placeholder(placeholder, window, cx);
                });
            }
            let mut field = v_flex()
                .gap(px(6.))
                .child(label(jsx("Pairing code")))
                .child(kit::input_field(&self.code, 396., false, cx).w_full());
            if let Some(machine) = &machine {
                field = field.child(div().tw_xs().text_color(theme.muted_foreground).child(crate::i18n::t_text(
                    "Create a link on {1}: Settings → Sharing & access → Authorized clients → Create link, then paste its code here.",
                    &[&machine.label],
                    None,
                )));
            }
            body = body.child(field);
        }
        let dialog = cx.entity().downgrade();
        let access_choices: Vec<kit::Choice> = ACCESS_LEVELS
            .iter()
            .map(|level| {
                let (name, description) = access_label(level);
                kit::choice(*level, name).icon(access_icon(level)).hint(description)
            })
            .collect();
        body = body.child(
            v_flex()
                .gap(px(6.))
                .child(label(jsx("What agents here may do there")))
                .child(
                    kit::select(
                        "link-access",
                        access_choices,
                        self.access.clone(),
                        move |value, _, cx| {
                            let _ = dialog.update(cx, |this, cx| {
                                this.access = value.to_string();
                                cx.notify();
                            });
                        },
                    )
                    .leading(lucide(access_icon(&self.access)).size(px(16.)).text_color(theme.foreground))
                    .width(398.)
                    .menu_width(398.)
                    .enabled(!busy),
                )
                .child(div().tw_xs().text_color(theme.muted_foreground).child(format!(
                    "{} {}",
                    access_label(&self.access).1,
                    jsx("An agent never gets more access there than its own mode here. Below full access, it can change only threads this link started, not that machine's own threads, projects or settings.")
                ))),
        );
        let ready = self.ready(cx);
        dialog::overlay("link-environment-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(
                dialog::popup("link-environment-popup", 448., cx)
                    .child(dialog::header(
                        title,
                        Some(jsx("Agents here can then launch, message and wait on threads there. It appears under Authorized clients in that environment's Sharing & access, where it can be revoked.").into()),
                        cx,
                    ))
                    .child(div().px_6().pb_6().child(body))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .px_6()
                            .pb_6()
                            .child(
                                dialog::button_with("link-cancel", None, jsx("Cancel"), Variant::Outline, !busy, cx)
                                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                            )
                            .child(
                                dialog::button_with(
                                    "link-submit",
                                    None,
                                    if busy { t("Linking…") } else { t_ctx("Link", "verb, links an environment") },
                                    Variant::Primary,
                                    !busy && ready,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                            ),
                    )
                    .child(
                        dialog::close_button("link-close", cx)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Health, health, status_text};
    use serde_json::json;

    #[test]
    fn link_health_reads_like_the_web() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z").unwrap().timestamp_millis();
        let link = |status: &str, expires: &str, error: Option<&str>| {
            json!({"status": status, "expiresAt": expires, "lastError": error})
        };
        assert_eq!(health(&link("expired", "2027-01-01T00:00:00Z", None), now), Health::Expired);
        assert_eq!(health(&link("reachable", "2026-11-30T00:00:00Z", None), now), Health::Expired);
        assert_eq!(
            health(&link("reachable", "2026-12-03T12:00:00Z", None), now),
            Health::Reachable { expires_in_days: Some(3) }
        );
        assert_eq!(
            health(&link("reachable", "2027-02-01T00:00:00Z", None), now),
            Health::Reachable { expires_in_days: None }
        );
        assert_eq!(health(&link("unreachable", "2027-02-01T00:00:00Z", None), now), Health::Unreachable(None));
        assert_eq!(
            health(&link("reachable", "2027-02-01T00:00:00Z", Some("refused")), now),
            Health::Failing("refused".into())
        );
        assert_eq!(status_text(&Health::Reachable { expires_in_days: Some(1) }), "Expires in 1 day. Link it again to renew.");
        assert_eq!(status_text(&Health::Unreachable(None)), "Not answering right now.");
    }
}
