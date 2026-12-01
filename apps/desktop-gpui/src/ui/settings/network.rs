//! Network access on Sharing & access (`ConnectionsSettings.tsx`'s network, endpoint and
//! Tailscale rows and their dialogs, `NetworkAccessDescription` and `AdvertisedEndpointListRow`
//! in `AuthorizedClientsSettings.tsx`), and the endpoints pairing links share. The Electron
//! shell's bridge (`DesktopServerExposure.ts`) is `crate::exposure` here; applying a change
//! restarts the server this client launched instead of the whole app.

use crate::i18n::{t, t_with};
use crate::ui::settings::kit::jsx;
use super::SettingsView;
use super::kit;
use super::panes::{PaneDialog, pretty, wide_input, xs_button};
use crate::exposure::{self, Mode};
use crate::model::toast::Toast;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, tip};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// The hosted app pairing links open (`DEFAULT_HOSTED_APP_URL`).
const HOSTED_APP_URL: &str = "https://app.t3.codes";

pub(super) struct NetworkState {
    /// `DesktopServerExposureState`, once read.
    pub state: Option<Value>,
    pub endpoints: Vec<Value>,
    pub error: Option<String>,
    pub updating: bool,
    pub tailscale_updating: bool,
    /// `isAdvertisedEndpointListExpanded`.
    pub expanded: bool,
    /// The endpoint pairing links use by default (`defaultAdvertisedEndpointKey`).
    pub default_key: Option<String>,
    pub port_input: Entity<InputState>,
    /// Pairing links whose share panel is open, and the endpoint each panel picked.
    pub share_open: HashSet<String>,
    pub share_endpoint: HashMap<String, String>,
    seq: u64,
    _subscriptions: Vec<Subscription>,
}

impl NetworkState {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let port_input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![cx.subscribe(&port_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })];
        Self {
            state: None,
            endpoints: Vec::new(),
            error: None,
            updating: false,
            tailscale_updating: false,
            expanded: false,
            default_key: load_default_key(),
            port_input,
            share_open: HashSet::new(),
            share_endpoint: HashMap::new(),
            seq: 0,
            _subscriptions: subscriptions,
        }
    }

    fn mode(&self) -> Option<&str> {
        self.state.as_ref()?.get("mode")?.as_str()
    }

    pub fn accessible(&self) -> bool {
        self.mode() == Some("network-accessible")
    }

    /// The Tailscale HTTPS endpoint, when Tailscale reports a MagicDNS name.
    fn tailscale_https(&self) -> Option<&Value> {
        self.endpoints.iter().find(|e| is_tailscale_https(e))
    }

    /// The endpoints network access lists: everything but Tailscale HTTPS, while it is on.
    fn network_endpoints(&self) -> Vec<&Value> {
        if !self.accessible() {
            return Vec::new();
        }
        self.endpoints
            .iter()
            .filter(|e| !is_tailscale_https(e))
            .collect()
    }

    /// What pairing links can share: the network endpoints, then Tailscale HTTPS.
    pub fn shareable_endpoints(&self) -> Vec<Value> {
        let mut endpoints: Vec<Value> =
            self.network_endpoints().into_iter().cloned().collect();
        if let Some(tailscale) = self.tailscale_https() {
            endpoints.push(tailscale.clone());
        }
        endpoints
    }

    /// `defaultDesktopAdvertisedEndpointKey`.
    pub fn default_endpoint_key(&self) -> Option<String> {
        let network: Vec<Value> = self.network_endpoints().into_iter().cloned().collect();
        select_pairing_endpoint(&network, self.default_key.as_deref())
            .or_else(|| {
                let tailscale: Vec<Value> = self.tailscale_https().cloned().into_iter().collect();
                select_pairing_endpoint(&tailscale, self.default_key.as_deref())
            })
            .map(|e| default_preference_key(&e))
    }
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(super) fn is_tailscale_https(endpoint: &Value) -> bool {
    str_of(endpoint, "id").starts_with("tailscale-magicdns:")
}

/// `endpointDefaultPreferenceKey`.
pub(super) fn default_preference_key(endpoint: &Value) -> String {
    let id = str_of(endpoint, "id");
    if id.starts_with("desktop-loopback:") {
        return "desktop-core:loopback:http".into();
    }
    if id.starts_with("desktop-lan:") {
        return "desktop-core:lan:http".into();
    }
    if id.starts_with("tailscale-ip:") {
        return "tailscale:ip:http".into();
    }
    if id.starts_with("vpn-ip:") {
        return id.to_owned();
    }
    if is_tailscale_https(endpoint) {
        return "tailscale:magicdns:https".into();
    }
    let scheme = url::Url::parse(str_of(endpoint, "httpBaseUrl"))
        .map(|u| u.scheme().to_owned())
        .unwrap_or_else(|_| "unknown".into());
    format!(
        "{}:{}:{scheme}:{}",
        endpoint.pointer("/provider/id").and_then(Value::as_str).unwrap_or_default(),
        str_of(endpoint, "reachability"),
        str_of(endpoint, "label")
    )
}

/// `selectPairingEndpoint`.
pub(super) fn select_pairing_endpoint(endpoints: &[Value], key: Option<&str>) -> Option<Value> {
    let available: Vec<&Value> = endpoints
        .iter()
        .filter(|e| str_of(e, "status") != "unavailable")
        .collect();
    if let Some(key) = key
        && let Some(found) = available
            .iter()
            .find(|e| default_preference_key(e) == key)
    {
        return Some((*found).clone());
    }
    available
        .iter()
        .find(|e| e.get("isDefault") == Some(&json!(true)))
        .or_else(|| {
            available
                .iter()
                .find(|e| str_of(e, "reachability") != "loopback")
        })
        .or_else(|| {
            available.iter().find(|e| {
                e.pointer("/compatibility/hostedHttpsApp").and_then(Value::as_str)
                    == Some("compatible")
            })
        })
        .map(|e| (*e).clone())
}

/// `resolveDesktopPairingUrl`: the endpoint's `/pair` with the credential in the fragment.
pub(super) fn desktop_pairing_url(endpoint_url: &str, credential: &str) -> Option<String> {
    let mut url = url::Url::parse(endpoint_url).ok()?;
    url.set_path("/pair");
    url.set_query(None);
    url.set_fragment(Some(&format!("token={}", encode(credential))));
    Some(url.to_string())
}

/// `resolveHostedPairingUrl`: the hosted app's `/pair`, for an HTTPS endpoint.
pub(super) fn hosted_pairing_url(endpoint_url: &str, credential: &str) -> Option<String> {
    let endpoint = url::Url::parse(endpoint_url).ok()?;
    if endpoint.scheme() != "https" {
        return None;
    }
    let mut url = url::Url::parse(HOSTED_APP_URL).ok()?.join("/pair").ok()?;
    url.query_pairs_mut().append_pair("host", endpoint_url);
    url.set_fragment(Some(&format!("token={}", encode(credential))));
    Some(url.to_string())
}

/// `URLSearchParams` encoding for the fragment's one value.
fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// `resolveAdvertisedEndpointPairingUrl`.
pub(super) fn endpoint_pairing_url(endpoint: &Value, credential: &str) -> Option<String> {
    let base = str_of(endpoint, "httpBaseUrl");
    let hosted = endpoint
        .pointer("/compatibility/hostedHttpsApp")
        .and_then(Value::as_str)
        == Some("compatible");
    hosted
        .then(|| hosted_pairing_url(base, credential))
        .flatten()
        .or_else(|| desktop_pairing_url(base, credential))
}

pub(super) fn is_hosted_pairing_url(url: &str) -> bool {
    url::Url::parse(url)
        .is_ok_and(|u| u.path() == "/pair" && u.query_pairs().any(|(key, _)| key == "host"))
}

/// `endpointShareHint`.
pub(super) fn share_hint(endpoint: &Value, url: &str) -> &'static str {
    if is_hosted_pairing_url(url) {
        return "Opens the hosted app, no install needed";
    }
    match str_of(endpoint, "reachability") {
        "lan" => "Devices on the same network",
        "private-network" => "Devices on your private network",
        "public" => "Reachable from anywhere",
        _ => "Clients on this machine",
    }
}

/// `isQrShareableEndpoint`: another device scanning a loopback link would dial itself.
pub(super) fn qr_shareable(endpoint: &Value) -> bool {
    str_of(endpoint, "status") != "unavailable" && str_of(endpoint, "reachability") != "loopback"
}

fn default_key_path() -> Option<std::path::PathBuf> {
    let dir = match std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        Some(dir) => std::path::PathBuf::from(dir),
        None => dirs::config_dir()?.join("t3code-gpui"),
    };
    Some(dir.join("default-endpoint.json"))
}

/// The web keeps the default endpoint in its UI state store, per device.
fn load_default_key() -> Option<String> {
    let bytes = std::fs::read(default_key_path()?).ok()?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()?
        .get("defaultAdvertisedEndpointKey")?
        .as_str()
        .map(str::to_owned)
}

fn save_default_key(key: &str) {
    let Some(path) = default_key_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, json!({"defaultAdvertisedEndpointKey": key}).to_string());
}

/// `isTailscaleServePortValid`.
fn parse_port(text: &str) -> Option<u16> {
    let text = text.trim();
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse::<u16>().ok().filter(|port| *port >= 1)
}

impl SettingsView {
    /// Whether this page manages the server this client launched (`canManageLocalBackend`).
    pub(super) fn manages_local_backend(&self) -> bool {
        crate::backend::http_base().is_some() && self.panes.access.can("environment:maintain")
    }

    /// `desktopNetworkAccessStateAtom`: the exposure state and the endpoints it advertises,
    /// read off the UI thread (Tailscale is a subprocess and a network probe).
    pub(super) fn load_network(&mut self, cx: &mut Context<Self>) {
        let Some(port) = crate::backend::port() else {
            return;
        };
        let network = &mut self.panes.network;
        network.seq += 1;
        let seq = network.seq;
        let http = self.stores.client.http_client();
        let reply = self.stores.client.spawn(async move {
            let settings = exposure::Settings::load();
            let interfaces = exposure::interfaces();
            let (state, _) = exposure::resolve(&settings, port, &interfaces);
            let endpoints = exposure::advertised_endpoints(&state, port, &interfaces, &http).await;
            (state.to_json(), endpoints)
        });
        cx.spawn(async move |this, cx| {
            let Ok((state, endpoints)) = reply.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let network = &mut this.panes.network;
                if network.seq != seq {
                    return;
                }
                network.state = Some(state);
                network.endpoints = endpoints;
                cx.notify();
            });
        })
        .detach();
    }

    /// `setServerExposureMode`: saves the mode, then restarts the server when its binding
    /// changes. Refused while no address could reach it.
    fn apply_network_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if !self.manages_local_backend() {
            return;
        }
        let port = crate::backend::port().unwrap_or(0);
        let mut settings = exposure::Settings::load();
        let previous = settings.clone();
        settings.server_exposure_mode = mode;
        let (_, unavailable) = exposure::resolve(&settings, port, &exposure::interfaces());
        let network = &mut self.panes.network;
        network.error = None;
        let failure = if unavailable {
            Some(format!(
                "No reachable network address is available for desktop network access on port {port}."
            ))
        } else {
            settings
                .save()
                .err()
                .map(|_| format!("Failed to persist desktop server exposure mode {}.", mode.as_str()))
        };
        if let Some(message) = failure {
            network.error = Some(message.clone());
            self.stores.show_toast(
                Toast::error(t("Could not update network access"))
                    .description(message)
                    .stacked(),
                cx,
            );
            cx.notify();
            return;
        }
        if settings != previous || crate::backend::needs_restart(&settings) {
            self.stores.client.restart_server();
        }
        self.load_network(cx);
        cx.notify();
    }

    fn apply_tailscale_serve(&mut self, enabled: bool, port: u16, cx: &mut Context<Self>) {
        if !self.manages_local_backend() {
            return;
        }
        let mut settings = exposure::Settings::load();
        let previous = settings.clone();
        settings.tailscale_serve_enabled = enabled;
        settings.tailscale_serve_port = port;
        if settings.save().is_err() {
            let message = format!(
                "Failed to persist desktop Tailscale Serve settings (enabled: {enabled}, port: {port})."
            );
            self.panes.network.error = Some(message.clone());
            self.stores.show_toast(
                Toast::error(t(if enabled {
                    "Could not set up Tailscale HTTPS"
                } else {
                    "Could not disable Tailscale HTTPS"
                }))
                .description(message)
                .stacked(),
                cx,
            );
            cx.notify();
            return;
        }
        if settings != previous {
            self.stores.client.restart_server();
        }
        self.load_network(cx);
        cx.notify();
    }

    fn set_default_endpoint(&mut self, endpoint: &Value, cx: &mut Context<Self>) {
        let key = default_preference_key(endpoint);
        save_default_key(&key);
        self.panes.network.default_key = Some(key);
        cx.notify();
    }

    fn start_tailscale_setup(&mut self, endpoint: Value, window: &mut Window, cx: &mut Context<Self>) {
        let port = self
            .panes
            .network
            .state
            .as_ref()
            .and_then(|s| s.get("tailscaleServePort"))
            .and_then(Value::as_u64)
            .unwrap_or(exposure::DEFAULT_TAILSCALE_SERVE_PORT as u64);
        self.panes
            .network
            .port_input
            .update(cx, |state, cx| state.set_value(port.to_string(), window, cx));
        self.panes.dialog = Some(PaneDialog::TailscaleSetup(endpoint));
        self.panes.dialog_focus.focus(window, cx);
        cx.notify();
    }

    /// The Network access row, the endpoint rows it expands, and the Tailscale HTTPS row.
    pub(super) fn render_network_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let network = &self.panes.network;
        let accessible = network.accessible();
        let endpoints: Vec<Value> = network.network_endpoints().into_iter().cloned().collect();
        let default_key = network.default_endpoint_key();
        let default_endpoint = select_pairing_endpoint(&endpoints, network.default_key.as_deref());
        let hidden = endpoints.len().saturating_sub(1);
        let expanded = network.expanded;
        let state = network.state.clone();
        let description: AnyElement = if accessible {
            match &default_endpoint {
                Some(endpoint) => {
                    let url = str_of(endpoint, "httpBaseUrl").to_owned();
                    let summary = h_flex()
                        .min_w_0()
                        .items_baseline()
                        .gap_2()
                        .child(div().min_w_0().truncate().child(url))
                        .when(hidden > 0, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .tw_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(if expanded {
                                        t("Hide")
                                    } else {
                                        format!("+{hidden}")
                                    }),
                            )
                        });
                    let (muted, foreground) = (theme.muted_foreground, theme.foreground);
                    h_flex()
                        .min_w_0()
                        .max_w_full()
                        .items_baseline()
                        .gap_1()
                        .child(div().flex_none().child(jsx("Reachable at")))
                        .child(if hidden > 0 {
                            div()
                                .id("network-endpoints-toggle")
                                .min_w_0()
                                .border_b_1()
                                .border_dashed()
                                .border_color(muted.opacity(0.6))
                                .text_color(muted)
                                .cursor_pointer()
                                .hover(move |s| s.border_color(foreground).text_color(foreground))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.panes.network.expanded ^= true;
                                    cx.notify();
                                }))
                                .child(summary)
                                .into_any_element()
                        } else {
                            summary.into_any_element()
                        })
                        .into_any_element()
                }
                None => {
                    let state = state.clone().unwrap_or(Value::Null);
                    let text = match (
                        state.get("endpointUrl").and_then(Value::as_str),
                        state.get("advertisedHost").and_then(Value::as_str),
                    ) {
                        (Some(url), _) => t_with("Reachable at {url}", &[("url", url)]),
                        (None, Some(host)) => {
                            t_with("Exposed on all interfaces. Pairing links use {host}.", &[("host", host)])
                        }
                        (None, None) => t("Exposed on all interfaces."),
                    };
                    pretty(text).into_any_element()
                }
            }
        } else if state.is_some() {
            pretty(t("Limited to this machine.")).into_any_element()
        } else {
            pretty(t("Loading…")).into_any_element()
        };
        let enabled = state.is_some() && !network.updating;
        let view = cx.entity().downgrade();
        let mut row = kit::row("access-network", t("Network access"))
            .desc(description)
            .control(kit::switch(
                "access-network",
                accessible,
                enabled,
                move |checked, window, cx| {
                    let mode = if checked {
                        Mode::NetworkAccessible
                    } else {
                        Mode::LocalOnly
                    };
                    let _ = view.update(cx, |this, cx| {
                        this.panes.dialog = Some(PaneDialog::NetworkAccess(mode));
                        this.panes.dialog_focus.focus(window, cx);
                        cx.notify();
                    });
                },
                cx,
            ));
        if let Some(error) = &network.error {
            row = row.status(div().text_color(theme.danger).child(error.clone()));
        }
        let mut rows = vec![row.into_any_element()];
        if expanded {
            for endpoint in &endpoints {
                rows.push(self.render_endpoint_row(endpoint, default_key.as_deref(), cx));
            }
        }
        rows.push(self.render_tailscale_row(cx));
        rows
    }

    fn render_tailscale_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let network = &self.panes.network;
        let tailscale = network.tailscale_https().cloned();
        let description = match &tailscale {
            Some(endpoint) if str_of(endpoint, "status") == "available" => {
                str_of(endpoint, "httpBaseUrl").to_owned()
            }
            Some(_) => t("Use Tailscale Serve to expose this backend through a MagicDNS HTTPS URL."),
            None => {
                let state = network.state.clone().unwrap_or(Value::Null);
                let off = network.state.is_some()
                    && state.get("mode").and_then(Value::as_str) != Some("network-accessible")
                    && state.get("tailscaleServeEnabled") != Some(&json!(true));
                if off {
                    t("Turn on Network access to detect Tailscale.")
                } else {
                    t("Start Tailscale to set up HTTPS access through MagicDNS.")
                }
            }
        };
        let updating = network.tailscale_updating;
        let row = kit::row("access-tailscale", t("Tailscale HTTPS")).desc(pretty(description));
        match tailscale {
            Some(endpoint) => {
                let available = str_of(&endpoint, "status") == "available";
                let view = cx.entity().downgrade();
                row.control(kit::switch(
                    "access-tailscale",
                    available,
                    !updating,
                    move |checked, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if checked {
                                this.start_tailscale_setup(endpoint.clone(), window, cx);
                            } else {
                                this.panes.dialog = Some(PaneDialog::TailscaleDisable);
                                this.panes.dialog_focus.focus(window, cx);
                                cx.notify();
                            }
                        });
                    },
                    cx,
                ))
                .into_any_element()
            }
            None => row.into_any_element(),
        }
    }

    /// `AdvertisedEndpointListRow`.
    fn render_endpoint_row(
        &self,
        endpoint: &Value,
        default_key: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = str_of(endpoint, "id").to_owned();
        let available = str_of(endpoint, "status") == "available";
        let is_default = default_key == Some(default_preference_key(endpoint).as_str());
        let tailscale = is_tailscale_https(endpoint);
        let needs_setup = tailscale && !available;
        let can_disable = tailscale && available;
        let updating = self.panes.network.tailscale_updating;
        let url = str_of(endpoint, "httpBaseUrl").to_owned();
        let card = theme.background.blend(crate::theme::extra(cx).card.opacity(0.4));
        let mut actions = h_flex().ml_auto().min_h(px(28.)).flex_none().gap_2();
        if is_default {
            actions = actions.child(
                div()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .px(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.primary.opacity(0.3))
                    .bg(card.blend(theme.primary.opacity(0.1)))
                    .tw(10., 14.)
                    .text_color(theme.primary)
                    .child(t("Default")),
            );
        }
        if needs_setup {
            let target = endpoint.clone();
            actions = actions.child(
                xs_button(
                    SharedString::from(format!("endpoint-setup-{id}")),
                    None,
                    t(if updating { "Restarting…" } else { "Setup" }),
                    Variant::Outline,
                    !updating,
                    cx,
                )
                .when(!updating, |b| {
                    b.on_click(cx.listener(move |this, _, window, cx| {
                        this.start_tailscale_setup(target.clone(), window, cx)
                    }))
                }),
            );
        }
        if can_disable {
            actions = actions.child(
                xs_button(
                    SharedString::from(format!("endpoint-disable-{id}")),
                    None,
                    t(if updating { "Restarting…" } else { "Disable" }),
                    Variant::DestructiveOutline,
                    !updating,
                    cx,
                )
                .when(!updating, |b| {
                    b.on_click(cx.listener(|this, _, window, cx| {
                        this.panes.dialog = Some(PaneDialog::TailscaleDisable);
                        this.panes.dialog_focus.focus(window, cx);
                        cx.notify();
                    }))
                }),
            );
        }
        if !needs_setup && !is_default {
            let target = endpoint.clone();
            actions = actions.child(
                xs_button(
                    SharedString::from(format!("endpoint-default-{id}")),
                    None,
                    jsx("Set as default"),
                    Variant::Outline,
                    true,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_default_endpoint(&target, cx))),
            );
        }
        div()
            .relative()
            .px_4()
            .py_3()
            .when(!available, |d| d.bg(card.blend(theme.muted.opacity(0.15))))
            .when(is_default, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_2()
                        .bottom_2()
                        .left_0()
                        .w_1()
                        .rounded_r_full()
                        .bg(theme.primary),
                )
            })
            .child(
                h_flex()
                    .min_h(px(28.))
                    .min_w_0()
                    .gap_3()
                    .child(
                        h_flex()
                            .min_h(px(28.))
                            .min_w_0()
                            .flex_1()
                            .gap_3()
                            .child(
                                div()
                                    .flex_none()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(str_of(endpoint, "label").to_owned()),
                            )
                            .when(!needs_setup, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("endpoint-url-{id}")))
                                        .min_w_0()
                                        .truncate()
                                        .tw(12., 20.)
                                        .text_color(theme.muted_foreground)
                                        .tooltip(tip(url.clone()))
                                        .child(url.clone()),
                                )
                            })
                            .when(!available, |d| {
                                d.child(
                                    div()
                                        .h(px(24.))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .px(px(6.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(theme.border.opacity(0.7))
                                        .tw(10., 14.)
                                        .text_color(theme.muted_foreground)
                                        .child(jsx("Setup required")),
                                )
                            }),
                    )
                    .child(actions),
            )
            .into_any_element()
    }

    /// "Enable network access?" / "Disable network access?".
    pub(super) fn render_network_dialog(&mut self, mode: Mode, cx: &mut Context<Self>) -> AnyElement {
        let enabling = mode == Mode::NetworkAccessible;
        let updating = self.panes.network.updating;
        let enabled = self.manages_local_backend() && !updating;
        dialog::popup("network-access-dialog", 512., cx)
            .child(dialog::header(
                t(if enabling {
                    "Enable network access?"
                } else {
                    "Disable network access?"
                }),
                Some(t(if enabling {
                    "Let your other devices connect to T3 Code over the network. Pair devices to give them access. T3 Code will restart."
                } else {
                    "Devices connected over your local network will disconnect. Existing tunnels, such as T3 Connect or Tailscale HTTPS, keep working. T3 Code will restart."
                })
                .into()),
                cx,
            ))
            .child(
                dialog::footer(cx)
                    .child(
                        dialog::button_with("network-cancel", None, t("Cancel"), Variant::Outline, !updating, cx)
                            .when(!updating, |b| {
                                b.on_click(cx.listener(|this, _, window, cx| this.close_pane_dialog(window, cx)))
                            }),
                    )
                    .child(
                        dialog::button_with(
                            "network-confirm",
                            None,
                            t(if updating {
                                "Restarting…"
                            } else if enabling {
                                "Restart and enable"
                            } else {
                                "Restart and disable"
                            }),
                            Variant::Primary,
                            enabled,
                            cx,
                        )
                        .when(enabled, |b| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                this.close_pane_dialog(window, cx);
                                this.apply_network_mode(mode, cx);
                            }))
                        }),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_tailscale_disable_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let updating = self.panes.network.tailscale_updating;
        let enabled = self.manages_local_backend() && !updating;
        dialog::popup("tailscale-disable-dialog", 512., cx)
            .child(dialog::header(
                jsx("Disable Tailscale HTTPS?"),
                Some(jsx("T3 Code will restart the local backend without Tailscale Serve.").into()),
                cx,
            ))
            .child(
                dialog::footer(cx)
                    .child(
                        dialog::button_with("tailscale-disable-cancel", None, t("Cancel"), Variant::Outline, !updating, cx)
                            .when(!updating, |b| {
                                b.on_click(cx.listener(|this, _, window, cx| this.close_pane_dialog(window, cx)))
                            }),
                    )
                    .child(
                        dialog::button_with(
                            "tailscale-disable-confirm",
                            None,
                            t(if updating { "Restarting…" } else { "Restart and disable" }),
                            Variant::Destructive,
                            enabled,
                            cx,
                        )
                        .when(enabled, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| {
                                let port = this
                                    .panes
                                    .network
                                    .state
                                    .as_ref()
                                    .and_then(|s| s.get("tailscaleServePort"))
                                    .and_then(Value::as_u64)
                                    .unwrap_or(exposure::DEFAULT_TAILSCALE_SERVE_PORT as u64)
                                    as u16;
                                this.close_pane_dialog(window, cx);
                                this.apply_tailscale_serve(false, port, cx);
                            }))
                        }),
                    ),
            )
            .into_any_element()
    }

    /// "Set up Tailscale HTTPS?": the Serve port and the URL it gives.
    pub(super) fn render_tailscale_setup_dialog(
        &mut self,
        endpoint: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let network = &self.panes.network;
        let updating = network.tailscale_updating;
        let text = network.port_input.read(cx).value().to_string();
        let port = parse_port(&text);
        let base = str_of(endpoint, "httpBaseUrl");
        let pending = match (url::Url::parse(base), port) {
            (Ok(mut url), Some(port)) => {
                let _ = url.set_port(Some(port).filter(|p| *p != 443));
                Some(url.to_string().trim_end_matches('/').to_owned())
            }
            (Ok(_), None) => Some(base.to_owned()),
            _ => None,
        };
        let enabled = self.manages_local_backend() && !updating && port.is_some();
        let input = network.port_input.clone();
        dialog::popup("tailscale-setup-dialog", 448., cx)
            .child(dialog::header(
                jsx("Set up Tailscale HTTPS?"),
                Some(jsx("T3 Code will restart the local backend with Tailscale Serve enabled and ask Tailscale to proxy HTTPS traffic to this backend.").into()),
                cx,
            ))
            .child(
                v_flex()
                    .gap_4()
                    .px_6()
                    .pb_6()
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(jsx("HTTPS port")),
                            )
                            .child(div().mt_2().child(wide_input(&input, cx)))
                            .when(port.is_none(), |d| {
                                d.child(
                                    div()
                                        .mt_2()
                                        .tw_xs()
                                        .text_color(theme.danger)
                                        .child(jsx("Enter a port from 1 to 65535.")),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.border.opacity(0.7))
                            .bg(theme.muted.opacity(0.2))
                            .px_3()
                            .py_2()
                            .child(
                                div()
                                    .tw_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .child(jsx("HTTPS endpoint")),
                            )
                            .child(
                                div()
                                    .id("tailscale-setup-endpoint")
                                    .mt_1()
                                    .truncate()
                                    .tw_sm()
                                    .text_color(theme.foreground)
                                    .when_some(pending.clone(), |d, url| d.tooltip(tip(url)))
                                    .child(pending.unwrap_or_else(|| t("Pending MagicDNS endpoint"))),
                            ),
                    ),
            )
            .child(
                dialog::footer(cx)
                    .child(
                        dialog::button_with("tailscale-setup-cancel", None, t("Cancel"), Variant::Outline, !updating, cx)
                            .when(!updating, |b| {
                                b.on_click(cx.listener(|this, _, window, cx| this.close_pane_dialog(window, cx)))
                            }),
                    )
                    .child(
                        dialog::button_with(
                            "tailscale-setup-confirm",
                            None,
                            t(if updating { "Restarting…" } else { "Restart and enable" }),
                            Variant::Primary,
                            enabled,
                            cx,
                        )
                        .when_some(port.filter(|_| enabled), |b, port| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                this.close_pane_dialog(window, cx);
                                this.apply_tailscale_serve(true, port, cx);
                            }))
                        }),
                    ),
            )
            .into_any_element()
    }

    /// A pairing link's share panel (`PairingLinkListRow`'s QR panel): the endpoint to reach
    /// this machine by, the URL with its copy button, copying the code alone, and the QR code.
    pub(super) fn render_share_panel(
        &self,
        link_id: &str,
        credential: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let network = &self.panes.network;
        let options: Vec<(Value, String)> = network
            .shareable_endpoints()
            .into_iter()
            .filter(|e| str_of(e, "status") != "unavailable")
            .filter_map(|e| endpoint_pairing_url(&e, credential).map(|url| (e, url)))
            .collect();
        let default_key = network.default_endpoint_key();
        let picked = network.share_endpoint.get(link_id);
        let selected = picked
            .and_then(|id| options.iter().find(|(e, _)| str_of(e, "id") == id))
            .or_else(|| {
                default_key.as_ref().and_then(|key| {
                    options
                        .iter()
                        .find(|(e, _)| default_preference_key(e) == *key)
                })
            })
            .or_else(|| options.iter().find(|(e, _)| qr_shareable(e)))
            .or(options.first())
            .cloned();
        let (url, qr_ok) = match &selected {
            Some((endpoint, url)) => (url.clone(), qr_shareable(endpoint)),
            None => (self.shareable_pairing_url(credential)?, true),
        };
        let selected_id = selected.as_ref().map(|(e, _)| str_of(e, "id").to_owned());
        let card = theme.background.blend(crate::theme::extra(cx).card.opacity(0.4));
        let chooser = (options.len() > 1).then(|| {
            v_flex()
                .gap(px(6.))
                .child(
                    div()
                        .tw_2xs()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(jsx("Reach this machine via")),
                )
                .children(options.iter().map(|(endpoint, option_url)| {
                    let id = str_of(endpoint, "id").to_owned();
                    let selected = selected_id.as_deref() == Some(id.as_str());
                    let hover = card.blend(theme.muted.opacity(0.2));
                    let link = link_id.to_owned();
                    h_flex()
                        .id(SharedString::from(format!("share-{link_id}-{id}")))
                        .w_full()
                        .items_baseline()
                        .gap_2()
                        .rounded(px(8.))
                        .border_1()
                        .px(px(10.))
                        .py(px(6.))
                        .cursor_pointer()
                        .map(|d| {
                            if selected {
                                d.border_color(theme.foreground.opacity(0.6))
                                    .bg(card.blend(theme.muted.opacity(0.3)))
                            } else {
                                d.border_color(theme.border.opacity(0.5))
                                    .hover(move |s| s.bg(hover))
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.panes
                                .network
                                .share_endpoint
                                .insert(link.clone(), id.clone());
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex_none()
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if selected {
                                    theme.foreground
                                } else {
                                    theme.muted_foreground
                                })
                                .child(str_of(endpoint, "label").to_owned()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .tw_2xs()
                                .text_color(theme.muted_foreground.opacity(0.7))
                                .child(t(share_hint(endpoint, option_url))),
                        )
                }))
        });
        let copy_url = url.clone();
        let code = credential.to_owned();
        let qr: AnyElement = if qr_ok {
            div()
                .flex_none()
                .rounded(px(12.))
                .bg(white())
                .p_3()
                .child(super::qr::qr_code(&url, 168., 1))
                .into_any_element()
        } else {
            div()
                .size(px(192.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border.opacity(0.5))
                .p_4()
                .child(
                    div()
                        .text_center()
                        .tw_2xs()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(jsx("No QR for this endpoint. Another device scanning a loopback link would dial itself; copy the URL for use on this machine instead.")),
                )
                .into_any_element()
        };
        Some(
            h_flex()
                .mt_3()
                .items_start()
                .justify_between()
                .gap_4()
                .border_t_1()
                .border_color(theme.border.opacity(0.5))
                .pt_3()
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .gap_3()
                        .children(chooser)
                        .child(
                            h_flex()
                                .gap_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(theme.border.opacity(0.6))
                                .bg(card.blend(theme.muted.opacity(0.3)))
                                .px(px(10.))
                                .py(px(6.))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("share-url-{link_id}")))
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .font_family(theme.mono_font_family.clone())
                                        .tw_2xs()
                                        .text_color(theme.muted_foreground)
                                        .tooltip(tip(url.clone()))
                                        .child(url.clone()),
                                )
                                .child(
                                    xs_button(
                                        SharedString::from(format!("share-copy-{link_id}")),
                                        None,
                                        t("Copy link"),
                                        Variant::Ghost,
                                        true,
                                        cx,
                                    )
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                                    }),
                                ),
                        )
                        .child(
                            h_flex().child(
                                xs_button(
                                    SharedString::from(format!("share-code-{link_id}")),
                                    None,
                                    jsx("Copy code only"),
                                    Variant::Ghost,
                                    true,
                                    cx,
                                )
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                                }),
                            ),
                        ),
                )
                .child(qr)
                .into_any_element(),
        )
    }

    /// `shareablePairingUrl`: the default endpoint's URL, else the exposure's own URL.
    pub(super) fn shareable_pairing_url(&self, credential: &str) -> Option<String> {
        let network = &self.panes.network;
        let endpoints = network.shareable_endpoints();
        select_pairing_endpoint(&endpoints, network.default_endpoint_key().as_deref())
            .and_then(|endpoint| endpoint_pairing_url(&endpoint, credential))
            .or_else(|| {
                let url = network.state.as_ref()?.get("endpointUrl")?.as_str()?;
                hosted_pairing_url(url, credential).or_else(|| desktop_pairing_url(url, credential))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        default_preference_key, desktop_pairing_url, hosted_pairing_url, parse_port, qr_shareable,
        select_pairing_endpoint,
    };
    use serde_json::{Value, json};

    fn endpoint(id: &str, base: &str, reachability: &str, status: &str) -> Value {
        json!({"id": id, "label": id, "httpBaseUrl": base, "reachability": reachability,
            "status": status, "provider": {"id": "desktop-core"},
            "compatibility": {"hostedHttpsApp": if base.starts_with("https") { "compatible" } else { "mixed-content-blocked" }}})
    }

    #[test]
    fn pairing_urls_match_the_web() {
        assert_eq!(
            desktop_pairing_url("http://10.0.0.5:3773/", "AB CD").as_deref(),
            Some("http://10.0.0.5:3773/pair#token=AB+CD")
        );
        assert_eq!(
            hosted_pairing_url("https://box.ts.net/", "Q").as_deref(),
            Some("https://app.t3.codes/pair?host=https%3A%2F%2Fbox.ts.net%2F#token=Q")
        );
        assert!(hosted_pairing_url("http://10.0.0.5:3773/", "Q").is_none());
    }

    #[test]
    fn the_default_endpoint_prefers_the_saved_choice_then_the_lan() {
        let loopback = endpoint("desktop-loopback:3773", "http://127.0.0.1:3773/", "loopback", "available");
        let mut lan = endpoint("desktop-lan:http://10.0.0.5:3773", "http://10.0.0.5:3773/", "lan", "available");
        lan["isDefault"] = json!(true);
        let tail = endpoint("tailscale-ip:http://100.70.0.1:3773", "http://100.70.0.1:3773/", "private-network", "available");
        let list = vec![loopback.clone(), lan.clone(), tail.clone()];
        assert_eq!(select_pairing_endpoint(&list, None).unwrap()["id"], lan["id"]);
        assert_eq!(
            select_pairing_endpoint(&list, Some("tailscale:ip:http")).unwrap()["id"],
            tail["id"]
        );
        assert_eq!(default_preference_key(&loopback), "desktop-core:loopback:http");
        assert!(!qr_shareable(&loopback));
        assert_eq!(parse_port("8443"), Some(8443));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("70000"), None);
    }
}
