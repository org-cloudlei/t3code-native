//! Linked environments (`LinkedEnvironmentsSettings.tsx`, `LinkMachineSelect.tsx`,
//! `LinkAccessPicker.tsx`): the machines an environment's agents may work on, and linking
//! another with a pairing code, minted on that machine when this client may.

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::super::kit;
use super::environments::EnvironmentsPane;
use crate::environment::EnvId;
use crate::environment::link_batch::{
    Attempt, BackOffer, BackSource, BackTarget, BatchMachine, ThroughRoute, back_block_label, failure_label,
    link_back_offer, link_through_routes,
};
pub use crate::environment::link_batch::{Health, health};
use std::collections::HashMap;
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
pub(super) const ANOTHER_ADDRESS: &str = "another-address";
/// `PEER_PAIRING_CODE_LABEL`.
const PEER_PAIRING_CODE_LABEL: &str = "T3 Code link";

/// One environment's `peerLinks.list`.
#[derive(Clone)]
pub(super) enum PeerLinks {
    Loading,
    Failed(String),
    Loaded(Vec<Value>),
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
pub(super) fn linkable_machines(stores: &Stores, source: Option<&EnvId>, links: &[Value], views: &[EnvironmentView], cx: &App) -> Vec<Machine> {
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
        .filter(|view| Some(&view.id) != source)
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
    let source_id = views.iter().find(|v| Some(&v.id) == source).map(id_of).unwrap_or_default();
    for discovered in &discovery.environments {
        let id = &discovered.environment.environment_id;
        if (source.is_some() && *id == source_id) || saved.contains(id) {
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
        self.ensure_sessions(&hosts, cx);
        // `usePeerLinkHosts`: only hosts whose links this client's session may read.
        let hosts: Vec<EnvId> = hosts.into_iter().filter(|h| self.session_grants(h, "access:read")).collect();
        self.load_peer_links(&hosts, cx);
        // A batch needs at least two other machines this app has saved.
        let other_machines = views.len().saturating_sub(1);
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
                        let (env, pane) = (env.clone(), pane.clone());
                        move |_, window, cx| LinkDialog::open(&stores, pane.clone(), &env, Prefill::default(), window, cx)
                    });
                let can_link = self.session_grants(&env, "access:write");
                let several_action = (can_link && other_machines > 1)
                    .then(|| super::link_several::action(&self.stores, pane.clone(), &env, cx));
                let actions = can_link.then(|| h_flex().gap_2().children(several_action).child(link));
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
                kit::section(title)
                    .when_some(actions, |section, actions| section.header_action(actions))
                    .children(rows)
                    .into_any_element()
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
    pub(super) fn confirm_forget(&mut self, host: &EnvId, target: &str, label: &str, window: &mut Window, cx: &mut Context<Self>) {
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

/// A Link dialog opened by something other than its own button, such as the map.
#[derive(Clone, Default)]
pub(super) struct Prefill {
    /// The machine to link to by environment id, or `ANOTHER_ADDRESS` with `address`.
    pub choice: Option<String>,
    pub address: Option<String>,
    /// With `address`: the machine there, and one of this app's environments that links to it
    /// at full access and so can get the pairing code from it.
    pub through: Option<ThroughRoute>,
}

/// Why minting a code failed (`PeerPairingCodeError.message`).
const MINT_NOT_ALLOWED: &str = "Your session there cannot create pairing codes. Paste a code from there instead.";
const MINT_UNAVAILABLE: &str = "Could not get a pairing code from there. Paste a code from there instead.";

/// `mintPairingCodeOn`: a one-use code minted on `env` with this client's own session there,
/// for a link with `access`.
pub(super) fn mint_code(
    stores: &Stores,
    env: &EnvId,
    access: &str,
    cx: &App,
) -> impl std::future::Future<Output = Result<String, &'static str>> + use<> {
    let connected = stores.environments.read(cx).phase(env) == crate::environment::Phase::Connected;
    let supports = stores
        .config_for(env, cx)
        .read(cx)
        .config
        .raw
        .pointer("/environment/capabilities/peerLinkPairingCodes")
        .and_then(Value::as_bool)
        == Some(true);
    let reply = (connected && supports).then(|| {
        stores.client.on(env).raw(
            "POST",
            "/api/auth/pairing-token",
            crate::client::RawBody::Json(json!({ "label": PEER_PAIRING_CODE_LABEL, "access": access, "purpose": "peer-link" })),
            std::time::Duration::from_secs(8),
        )
    });
    let access = access.to_owned();
    async move {
        let Some(reply) = reply else { return Err(MINT_UNAVAILABLE) };
        match reply.recv().await {
            Ok(Ok(minted))
                if minted.get("purpose").and_then(Value::as_str) == Some("peer-link")
                    && minted.get("access").and_then(Value::as_str) == Some(access.as_str()) =>
            {
                minted
                    .get("credential")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or(MINT_UNAVAILABLE)
            }
            Ok(Err((401 | 403, _))) => Err(MINT_NOT_ALLOWED),
            _ => Err(MINT_UNAVAILABLE),
        }
    }
}

/// `peerLinks.link` on `host`, its error kept as the server sent it.
pub(super) fn link_on(stores: &Stores, host: &EnvId, input: Value) -> impl std::future::Future<Output = Result<Value, String>> + use<> {
    let reply = stores.client.on(host).call_with_reply("peerLinks.link", input);
    async move { reply.recv().await.unwrap_or_else(|_| Err("Not connected".into())) }
}

/// `mcpClientScopes`: what an agent signed in at `access` holds.
fn mcp_client_scopes(access: &str) -> &'static [&'static str] {
    match access {
        "read-only" => &["orchestration:read"],
        "full-access" => &["orchestration:read", "orchestration:operate", "settings:write", "source-control:write"],
        _ => &["orchestration:read", "orchestration:operate"],
    }
}

impl EnvironmentsPane {
    /// `useEnvironmentScope`: whether this client's session on `env` grants `scope`.
    pub(super) fn session_grants(&self, env: &EnvId, scope: &str) -> bool {
        matches!(self.sessions.get(env), Some(super::environments::Session::Loaded(session)) if super::super::access::grants(session, scope))
    }

    /// Asks the connected ones of `envs` for this client's session there, once.
    pub(super) fn ensure_sessions(&mut self, envs: &[EnvId], cx: &mut Context<Self>) {
        for env in envs {
            if !self.sessions.contains_key(env) && self.stores.environments.read(cx).phase(env) == crate::environment::Phase::Connected {
                self.load_session(env, cx);
            }
        }
    }

    /// The environment's links, once loaded.
    pub(super) fn loaded_links(&self, env: &EnvId) -> Option<&[Value]> {
        match self.peer_links.get(env) {
            Some(PeerLinks::Loaded(links)) => Some(links),
            _ => None,
        }
    }

    /// `useLinkThroughRoutes`: the hosts this client may create links on that offer links, with
    /// their full-access links to other machines.
    pub(super) fn link_through_routes(&mut self, source: &EnvId, views: &[EnvironmentView], cx: &mut Context<Self>) -> Vec<ThroughRoute> {
        let hosts: Vec<EnvId> = views
            .iter()
            .filter(|v| &v.id != source && v.connected() && offers_links(&self.stores.config_for(&v.id, cx).read(cx).config))
            .map(|v| v.id.clone())
            .collect();
        self.ensure_sessions(&hosts, cx);
        let hosts: Vec<EnvId> = hosts.into_iter().filter(|h| self.session_grants(h, "access:write")).collect();
        self.load_peer_links(&hosts, cx);
        let lists: Vec<(EnvId, &[Value])> = hosts
            .iter()
            .filter_map(|h| self.loaded_links(h).map(|links| (h.clone(), links)))
            .collect();
        let source_id = self.environment_id_of(source, cx);
        link_through_routes(&source_id, source, &lists, chrono::Utc::now().timestamp_millis())
    }

    /// The environment's own id: the primary's as it named itself.
    pub(super) fn environment_id_of(&self, env: &EnvId, cx: &App) -> String {
        if env.is_primary() {
            self.stores.environments.read(cx).primary_id.clone().unwrap_or_default()
        } else {
            env.as_str().to_owned()
        }
    }

    /// `useLinkBackOffers`: whether linking `source` to each target can also link it back, and
    /// the source as the reverse link names it.
    pub(super) fn link_back_offers(
        &mut self,
        source: &EnvId,
        targets: &[EnvId],
        views: &[EnvironmentView],
        cx: &mut Context<Self>,
    ) -> (Option<BatchMachine>, HashMap<EnvId, BackOffer>) {
        let mut wanted: Vec<EnvId> = targets.to_vec();
        wanted.push(source.clone());
        self.ensure_sessions(&wanted, cx);
        let source_machine = linkable_machines(&self.stores, None, &[], views, cx)
            .into_iter()
            .find(|m| &m.env == source)
            .map(|m| batch_machine(&m, &self.environment_id_of(&m.env, cx)));
        let listed: Vec<EnvId> = targets
            .iter()
            .filter(|t| {
                self.stores.environments.read(cx).phase(t) == crate::environment::Phase::Connected
                    && offers_links(&self.stores.config_for(t, cx).read(cx).config)
                    && self.session_grants(t, "access:write")
            })
            .cloned()
            .collect();
        self.load_peer_links(&listed, cx);
        let mut offers = HashMap::new();
        let Some(source_machine) = source_machine else {
            return (None, offers);
        };
        let source_id = self.environment_id_of(source, cx);
        for target in targets {
            let Some(view) = views.iter().find(|v| &v.id == target) else { continue };
            let offer = link_back_offer(
                Some(BackTarget {
                    connected: view.connected(),
                    offers_links: offers_links(&self.stores.config_for(target, cx).read(cx).config),
                    writable: self.session_grants(target, "access:write"),
                    links: listed.contains(target).then(|| self.loaded_links(target)).flatten(),
                }),
                BackSource {
                    id: &source_id,
                    connected: source_machine.connected,
                    writable: self.session_grants(source, "access:write"),
                    urls: &source_machine.urls,
                },
            );
            offers.insert(target.clone(), offer);
        }
        (Some(source_machine), offers)
    }
}

pub(super) fn batch_machine(machine: &Machine, id: &str) -> BatchMachine {
    BatchMachine {
        env: machine.env.clone(),
        id: id.to_owned(),
        label: machine.label.clone(),
        connected: machine.connected,
        linked: machine.linked,
        urls: machine.urls.clone(),
    }
}

/// `LinkAccessPicker`: what agents on the linking machine may do on the linked one.
pub(super) fn access_picker(
    id: &'static str,
    access: &str,
    enabled: bool,
    on_change: impl Fn(String, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme().clone();
    let access_choices: Vec<kit::Choice> = ACCESS_LEVELS
        .iter()
        .map(|level| {
            let (name, description) = access_label(level);
            kit::choice(*level, name).icon(access_icon(level)).hint(description)
        })
        .collect();
    v_flex()
        .gap(px(6.))
        .child(
            div()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(jsx("What agents here may do there")),
        )
        .child(
            kit::select(id, access_choices, access.to_owned(), move |value, _, cx| on_change(value.to_string(), cx))
                .leading(lucide(access_icon(access)).size(px(16.)).text_color(theme.foreground))
                .width(398.)
                .menu_width(398.)
                .enabled(enabled),
        )
        .child(div().tw_xs().text_color(theme.muted_foreground).child(format!(
            "{} {}",
            access_label(access).1,
            jsx("An agent never gets more access there than its own mode here. Below full access, it can change only threads this link started, not that machine's own threads, projects or settings.")
        )))
}

/// A checkbox row with a title and a line under it, as the dialogs' "Also link back" options.
pub(super) fn check_row(id: impl Into<ElementId>, checked: bool, enabled: bool, title: String, detail: String, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .items_start()
        .gap(px(10.))
        .tw_sm()
        .when(enabled, |d| d.cursor_pointer())
        .child(div().mt(px(2.)).when(!enabled, |d| d.opacity(0.64)).child(super::super::access::checkbox(checked, cx)))
        .child(
            v_flex()
                .min_w_0()
                .gap_0p5()
                .child(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(title))
                .child(div().tw_xs().text_color(theme.muted_foreground).child(detail)),
        )
}

/// `LinkEnvironmentDialog`: one link flow. When this client is connected to the picked machine
/// and may create pairing links there, it mints the code itself; through another environment's
/// full-access link that one gets it; otherwise it asks for one.
pub(super) struct LinkDialog {
    stores: Stores,
    pane: WeakEntity<EnvironmentsPane>,
    source: EnvId,
    prefill: Prefill,
    choice: Option<String>,
    address: Entity<InputState>,
    code: Entity<InputState>,
    access: String,
    busy: bool,
    mint_failed: Vec<EnvId>,
    /// Machines that would not give a code through a link, so the dialog asks for one instead.
    through_failed: Vec<String>,
    also_link_back: bool,
    /// Whether the code field's placeholder names a saved machine, so it is set only on change.
    code_for_machine: Option<bool>,
    /// The locale `code`'s placeholder was set in.
    code_locale: &'static str,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// What the dialog shows for its current choice.
struct Choosing {
    machines: Vec<Machine>,
    machine: Option<Machine>,
    selected: Option<String>,
    needs_address: bool,
    can_mint: bool,
    through: Option<ThroughRoute>,
    via_label: String,
    prefilled_through: bool,
    back_source: Option<BatchMachine>,
    back_offer: BackOffer,
}

impl LinkDialog {
    pub(super) fn open(stores: &Stores, pane: WeakEntity<EnvironmentsPane>, source: &EnvId, prefill: Prefill, window: &mut Window, cx: &mut App) {
        let Some(pane_entity) = pane.upgrade() else { return };
        let dialog = cx.new(|cx| {
            let address = cx.new(|cx| {
                let state = InputState::new(window, cx).placeholder("https://box.example.ts.net");
                match &prefill.address {
                    Some(address) => state.default_value(address.clone()),
                    None => state,
                }
            });
            let code = cx.new(|cx| InputState::new(window, cx));
            let mut subscriptions: Vec<Subscription> = [&address, &code]
                .into_iter()
                .map(|input| {
                    cx.subscribe_in(input, window, |this: &mut Self, state, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter { .. } => this.submit(window, cx),
                        InputEvent::Change => {
                            // Machines found after typing began must not hide the address being typed.
                            if this.choice.is_none() && *state == this.address {
                                this.choice = Some(ANOTHER_ADDRESS.into());
                            }
                            cx.notify()
                        }
                        _ => {}
                    })
                })
                .collect();
            subscriptions.push(cx.observe(&pane_entity, |_, _, cx| cx.notify()));
            subscriptions.push(cx.observe(&stores.environments, |_, _, cx| cx.notify()));
            Self {
                stores: stores.clone(),
                pane,
                source: source.clone(),
                choice: prefill.choice.clone(),
                prefill,
                address,
                code,
                access: "approval-required".into(),
                busy: false,
                mint_failed: Vec::new(),
                through_failed: Vec::new(),
                also_link_back: false,
                code_for_machine: None,
                code_locale: "",
                focus: cx.focus_handle(),
                _subscriptions: subscriptions,
            }
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }

    fn choosing(&self, cx: &mut Context<Self>) -> Option<Choosing> {
        let pane = self.pane.upgrade()?;
        let views = self.stores.environment_views(cx);
        let source = self.source.clone();
        let access = self.access.clone();
        let typed = self.address.read(cx).value().to_string();
        pane.update(cx, |pane, cx| {
            let links = pane.loaded_links(&source).map(<[Value]>::to_vec).unwrap_or_default();
            let saved = linkable_machines(&pane.stores, Some(&source), &links, &views, cx);
            let routes = pane.link_through_routes(&source, &views, cx);
            // Machines this app has no entry for are still pickable when one of its
            // environments links to them at full access.
            let mut machines = saved.clone();
            for route in &routes {
                if saved.iter().all(|m| pane.environment_id_of(&m.env, cx) != route.environment_id) {
                    machines.push(Machine {
                        env: EnvId::new(&route.environment_id),
                        label: route.label.clone(),
                        icon: Lucide::Server,
                        connected: false,
                        connect_only: false,
                        linked: false,
                        urls: route.urls.clone(),
                    });
                }
            }
            let selected = self
                .choice
                .clone()
                .or(machines.is_empty().then(|| ANOTHER_ADDRESS.to_owned()));
            // Only for the machine the dialog opened for: another choice or address is another one.
            let prefilled_through = self
                .prefill
                .through
                .clone()
                .filter(|_| selected.as_deref() == Some(ANOTHER_ADDRESS) && typed == self.prefill.address.clone().unwrap_or_default());
            let machine = machines.iter().find(|m| Some(m.env.as_str()) == selected.as_deref()).cloned();
            let needs_address = selected.is_some() && machine.as_ref().is_none_or(|m| m.urls.is_empty());
            let can_mint = machine.as_ref().is_some_and(|m| {
                !needs_address
                    && m.connected
                    && pane.session_grants(&m.env, "access:write")
                    && !self.mint_failed.contains(&m.env)
            });
            if let Some(machine) = machine.as_ref().filter(|m| m.connected) {
                pane.ensure_sessions(std::slice::from_ref(&machine.env), cx);
            }
            // Minting with this client's own session there comes first: it needs no third machine.
            let candidate = prefilled_through.clone().or_else(|| {
                let machine = machine.as_ref().filter(|_| !can_mint)?;
                let id = pane.environment_id_of(&machine.env, cx);
                routes.iter().find(|r| r.environment_id == id).cloned()
            });
            let via = candidate.as_ref().and_then(|c| views.iter().find(|v| v.id == c.via));
            // The environment holding the link refuses a level this client's session there lacks.
            let may_pair_through = candidate.as_ref().is_some_and(|c| {
                pane.session_grants(&c.via, "access:write")
                    && mcp_client_scopes(&access).iter().all(|scope| pane.session_grants(&c.via, scope))
            });
            let through = candidate
                .filter(|c| via.is_some() && may_pair_through && !self.through_failed.contains(&c.environment_id));
            let target = machine.as_ref().map(|m| m.env.clone());
            let (back_source, offers) = pane.link_back_offers(&source, target.as_slice(), &views, cx);
            let back_offer = target
                .as_ref()
                .and_then(|t| offers.get(t).copied())
                .unwrap_or(BackOffer::Hidden);
            Some(Choosing {
                via_label: via.map(|v| v.label.clone()).unwrap_or_default(),
                prefilled_through: prefilled_through.is_some() && through == prefilled_through,
                machines,
                machine,
                selected,
                needs_address,
                can_mint,
                through,
                back_source,
                back_offer,
            })
        })
    }

    fn ready(&self, choosing: &Choosing, cx: &App) -> bool {
        choosing.through.is_some()
            || (choosing.selected.is_some()
                && (!choosing.needs_address || !self.address.read(cx).value().trim().is_empty())
                && (choosing.can_mint || !self.code.read(cx).value().trim().is_empty()))
    }

    fn pick(&mut self, choice: String, cx: &mut Context<Self>) {
        // The opt-in names one machine: it does not carry over to another.
        if self.choice.as_deref() != Some(choice.as_str()) {
            self.also_link_back = false;
        }
        self.choice = Some(choice);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy {
            overlay::close(window, cx);
        }
    }

    fn submit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(choosing) = self.choosing(cx) else { return };
        if self.busy || !self.ready(&choosing, cx) {
            return;
        }
        let Choosing { machine, needs_address, can_mint, through, via_label, back_source, back_offer, .. } = choosing;
        let typed = self.address.read(cx).value().trim().to_owned();
        let urls: Vec<String> = match &machine {
            Some(machine) if !needs_address => machine.urls.clone(),
            _ => vec![typed],
        };
        let Some((url, alternate)) = urls.split_first().map(|(u, rest)| (u.clone(), rest.to_vec())) else {
            return;
        };
        let access = self.access.clone();
        let stores = self.stores.clone();
        let source = self.source.clone();
        let source_label = stores.environment_view(&source, cx).map(|v| v.label).unwrap_or_default();
        let pasted = self.code.read(cx).value().trim().to_owned();
        let target_id = machine.as_ref().map(|m| {
            self.pane
                .upgrade()
                .map(|pane| pane.read(cx).environment_id_of(&m.env, cx))
                .unwrap_or_else(|| m.env.as_str().to_owned())
        });
        // A typed address links alone: only this app's own addresses name a machine.
        let expected = machine.clone().filter(|_| !needs_address).zip(target_id.clone());
        let mint = (through.is_none() && can_mint)
            .then(|| machine.as_ref().map(|m| (m.env.clone(), mint_code(&stores, &m.env, &access, cx))))
            .flatten();
        let pair_through = through.as_ref().map(|route| {
            stores.client.on(&route.via).call_with_reply(
                "peerLinks.pairLink",
                json!({ "environmentId": route.environment_id, "access": access }),
            )
        });
        let link_back = (self.also_link_back && back_offer == BackOffer::Offered)
            .then(|| back_source.zip(machine.as_ref().map(|m| m.env.clone())))
            .flatten();
        let back_mint = link_back.as_ref().map(|(source_machine, _)| mint_code(&stores, &source_machine.env, &access, cx));
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let input = if let (Some(route), Some(asked)) = (&through, pair_through) {
                let answer = asked.recv().await.ok().and_then(Result::ok);
                let credential = answer
                    .filter(|a| a.get("type").and_then(Value::as_str) == Some("credential"))
                    .and_then(|a| {
                        let urls: Vec<String> = a.get("urls")?.as_array()?.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                        let (url, alternate) = urls.split_first()?;
                        let mut input = json!({
                            "url": url,
                            "expectedEnvironmentId": a.get("environmentId")?,
                            "expectedLabel": a.get("label")?,
                            "pairingCode": a.get("credential")?,
                            "access": access,
                        });
                        if !alternate.is_empty() {
                            input["alternateUrls"] = json!(alternate);
                        }
                        Some(input)
                    });
                if credential.is_none() {
                    let _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        this.through_failed.push(route.environment_id.clone());
                        this.stores.show_toast(
                            Toast::error(t_with(
                                "{via} could not get a pairing code from {target}",
                                &[("via", &via_label), ("target", &route.label)],
                            ))
                            .description(t("Enter its address and a pairing code from it instead.")),
                            cx,
                        );
                        cx.notify();
                    });
                    return;
                }
                credential
            } else {
                let code = match mint {
                    Some((env, minted)) => match minted.await {
                        Ok(code) => Some(code),
                        Err(message) => {
                            let _ = this.update(cx, |this, cx| {
                                this.busy = false;
                                this.mint_failed.push(env);
                                this.stores.show_toast(Toast::error(t("Could not link the environment")).description(message), cx);
                                cx.notify();
                            });
                            return;
                        }
                    },
                    None => Some(pasted),
                };
                code.map(|code| {
                    let mut input = json!({ "url": url, "pairingCode": code, "access": access });
                    if !alternate.is_empty() {
                        input["alternateUrls"] = json!(alternate);
                    }
                    if let Some((machine, id)) = &expected {
                        input["expectedEnvironmentId"] = json!(id);
                        input["expectedLabel"] = json!(machine.label);
                    }
                    input
                })
            };
            let Some(input) = input else { return };
            let result = link_on(&stores, &source, input).await;
            // The link back is its own link, made on the other machine: it never undoes this one.
            let back = match (&result, link_back, back_mint) {
                // A typed address can answer as another machine: the picked one links back only if it did.
                (Ok(value), Some((source_machine, target)), Some(minted))
                    if value.get("environmentId").and_then(Value::as_str) == target_id.as_deref() =>
                {
                    let code = std::cell::RefCell::new(Some(minted));
                    let mint = async |_: &EnvId, _: &str| {
                        let minted = code.borrow_mut().take()?;
                        minted.await.ok()
                    };
                    let link = async |input: Value| link_on(&stores, &target, input).await;
                    Some(crate::environment::link_batch::link_with_minted_code(&source_machine, &access, &mint, &link).await)
                }
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(value) => {
                        let label = value.get("label").and_then(Value::as_str).unwrap_or_default().to_owned();
                        let names = [("source", source_label.as_str()), ("target", label.as_str())];
                        stores.show_toast(
                            Toast::success(if back == Some(Attempt::Linked) {
                                t_with("Linked {source} and {target} both ways", &names)
                            } else {
                                t_with("Linked {label}", &[("label", &label)])
                            }),
                            cx,
                        );
                        if let Some(Attempt::Failed { failure, detail }) = back {
                            stores.show_toast(
                                Toast::error(t_with("Could not link {target} back to {source}", &names))
                                    .description(detail.unwrap_or_else(|| failure_label(failure))),
                                cx,
                            );
                        }
                        let _ = this.pane.update(cx, |pane, cx| pane.refresh_peer_links(&source, cx));
                        if let Some(window) = cx.active_window() {
                            let _ = window.update(cx, |_, window, cx| overlay::close(window, cx));
                        }
                    }
                    Err(error) => {
                        stores.show_toast(
                            Toast::error(t("Could not link the environment")).description(crate::model::vcs::error_message(&error)),
                            cx,
                        );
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
        let source_label = self.stores.environment_view(&self.source, cx).map(|v| v.label);
        let choosing = self.choosing(cx);
        let ready = choosing.as_ref().is_some_and(|c| self.ready(c, cx));
        let Some(Choosing { machines, machine, selected, needs_address, can_mint, through, via_label, prefilled_through, back_offer, .. }) = choosing else {
            return div().into_any_element();
        };
        let title = match (&source_label, &through, &machine) {
            (None, _, _) => jsx("Link an environment"),
            (Some(source), Some(through), _) => t_with("Link {source} to {target}", &[("source", source), ("target", &through.label)]),
            (Some(source), None, None) => t_with("Link {label} to another machine", &[("label", source)]),
            (Some(source), None, Some(machine)) => t_with(
                "Link {source} to {target}",
                &[("source", source), ("target", &machine.label)],
            ),
        };
        let label = |text: String| {
            div()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(text)
        };
        let note = |text: String| div().tw_xs().text_color(theme.muted_foreground).child(text);
        let mut body = v_flex().gap_4();
        if !machines.is_empty() && !prefilled_through {
            let mut choices: Vec<kit::Choice> = machines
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
            body = body.child(note(jsx("Already linked. Linking again renews it with the access you pick.")));
        }
        if let Some(through) = &through {
            body = body.child(note(t_with(
                "{via} links to {target} at full access, so it gets the pairing code. No code to paste.",
                &[("via", &via_label), ("target", &through.label)],
            )));
        }
        if needs_address && through.is_none() {
            let mut field = v_flex()
                .gap(px(6.))
                .child(label(jsx("Address")))
                .child(kit::input_field(&self.address, 396., false, cx).w_full());
            if let Some(machine) = &machine {
                field = field.child(note(crate::i18n::t_text(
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
        if selected.is_some() && !can_mint && through.is_none() {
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
                field = field.child(note(crate::i18n::t_text(
                    "Create a link on {1}: Settings → Sharing & access → Authorized clients → Create link, then paste its code here.",
                    &[&machine.label],
                    None,
                )));
            }
            body = body.child(field);
        }
        let dialog = cx.entity().downgrade();
        body = body.child(access_picker(
            "link-access",
            &self.access,
            !busy,
            move |value, cx| {
                let _ = dialog.update(cx, |this, cx| {
                    this.access = value;
                    cx.notify();
                });
            },
            cx,
        ));
        if let (Some(machine), Some(source)) = (&machine, &source_label) {
            match back_offer {
                BackOffer::Offered => {
                    let names = [("source", source.as_str()), ("target", machine.label.as_str())];
                    body = body.child(
                        check_row(
                            "link-back",
                            self.also_link_back,
                            !busy,
                            t_with("Also link {target} back to {source}", &names),
                            t_with("Agents on {target} can then work on {source} too.", &names),
                            cx,
                        )
                        .when(!busy, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                this.also_link_back ^= true;
                                cx.notify();
                            }))
                        }),
                    );
                }
                BackOffer::Blocked(block) => {
                    body = body.child(note(back_block_label(block, source, &machine.label)));
                }
                BackOffer::Hidden => {}
            }
        }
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
            .into_any_element()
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
