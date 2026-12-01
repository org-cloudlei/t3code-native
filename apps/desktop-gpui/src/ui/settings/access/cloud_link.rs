//! T3 Connect for this machine in Sharing & access (`SavedEnvironmentRows.tsx`' `CloudLinkRow`,
//! `cloud/useCloudLinkController.ts`, `cloud/linkEnvironment.ts`,
//! `cloud/RelayClientInstallDialog.tsx`): linking it through T3 Connect, publishing agent
//! activity, holding webhooks while offline, and requiring approval for new devices.

use super::super::{SettingsView, kit, patch};
use crate::client::{ClientHandle, StreamItem};
use crate::environment::connect::relay::{Relay, RelayError, error_message};
use crate::environment::connect::session;
use crate::i18n::{t, t_with};
use crate::model::toast::Toast;
use crate::state::Stores;
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::kit::jsx;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use serde_json::{Value, json};
use std::time::Duration;

type OnToggle = Box<dyn Fn(bool, &mut Window, &mut App)>;

/// `CLOUD_LINK_REQUEST_TIMEOUT_MS`: linking can install the relay client and start a managed
/// tunnel before it answers.
const LINK_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// The server rechecks reachability as the tunnel's readiness changes.
const LINK_STATE_REFRESH: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(in crate::ui::settings) struct CloudLink {
    /// `GET /api/connect/link-state`.
    pub state: Option<Result<Value, String>>,
    pub loading: bool,
    pub operation_error: Option<String>,
    /// The account's tunnel cap when the relay refused a new tunnel at it.
    pub tunnel_limit: Option<u32>,
    pub used_at_refusal: Option<usize>,
    pub updating: bool,
    poll: Option<Task<()>>,
}

/// What the switches ask for (`CloudLinkDesiredState`).
#[derive(Clone, Copy)]
struct Desired {
    managed_tunnel: bool,
    publish: bool,
    hold_webhooks: Option<bool>,
}

fn flag(state: &Value, key: &str) -> Option<bool> {
    state.get(key).and_then(Value::as_bool)
}

/// `isManagedTunnelActive`: managed discovery must agree, since stale tunnel config after a
/// publish-only switch fails with `endpoint_provider_not_managed`.
pub(crate) fn managed_tunnel_active(state: &Value, provider_kind: Option<&str>) -> bool {
    let local = flag(state, "managedTunnelActive").unwrap_or(flag(state, "linked") == Some(true));
    flag(state, "linkRevoked") != Some(true) && local && provider_kind.is_none_or(|kind| kind == "cloudflare_tunnel")
}

/// `cloudChangeReplacesLink`: reaching `desired` links or relinks, which needs `relay:configure`.
fn change_replaces_link(state: &Value, provider_kind: Option<&str>, managed_tunnel: bool, publish: bool) -> bool {
    (managed_tunnel || publish)
        && (flag(state, "linked") != Some(true)
            || flag(state, "linkRevoked") == Some(true)
            || managed_tunnel_active(state, provider_kind) != managed_tunnel)
}

/// `formatConnectReachable`: "Tunnel connected · 4 connections · QUIC".
fn reachable_text(reachability: &Value) -> String {
    let mut parts = vec!["Tunnel connected".to_owned()];
    if let Some(count) = reachability.get("readyConnections").and_then(Value::as_i64) {
        parts.push(format!("{count} connection{}", if count == 1 { "" } else { "s" }));
    }
    if let Some(protocol) = reachability.get("protocol").and_then(Value::as_str) {
        parts.push(protocol.to_uppercase());
    }
    parts.join(" · ")
}

/// `connectReachabilityHelpUrl`.
fn reachability_help_url(cause: &str) -> String {
    let section = match cause {
        "not_linked" => "sign-in-account-or-link-problems",
        "edge_unreachable" => "port-7844-is-blocked-on-the-host",
        "origin_unreachable" | "unexpected_response" => "the-tunnel-works-but-t3-code-does-not-answer",
        "dns_failed" | "timeout" => "the-t3-connect-address-does-not-resolve-or-answer",
        _ => "the-hosts-tunnel-is-offline",
    };
    format!("https://github.com/pingdotgg/t3code/blob/main/docs/user/t3-connect-troubleshooting.md#{section}")
}

/// `CloudEnvironmentLinkError`: a message, and the relay's trace id when it sent one.
struct LinkError {
    message: String,
    trace_id: Option<String>,
    /// The relay refused a new tunnel for being at the account's cap.
    tunnel_limit: Option<u32>,
}

impl LinkError {
    fn new(message: String) -> Self {
        Self { message, trace_id: None, tunnel_limit: None }
    }

    /// `decodedRelayClientError`.
    fn relay(message: String, error: &RelayError, action: &str) -> Self {
        let (trace_id, tunnel_limit) = match error {
            RelayError::Status { body, trace_id, .. } => (
                trace_id.clone(),
                (body.get("_tag").and_then(Value::as_str) == Some("RelayEnvironmentLinkLimitExceededError"))
                    .then(|| body.get("maxTunnels").and_then(Value::as_u64).map(|n| n as u32))
                    .flatten(),
            ),
            _ => (None, None),
        };
        Self {
            message: t_with("{message}: {detail}", &[("message", &message), ("detail", &error_message(error, action))]),
            trace_id,
            tunnel_limit,
        }
    }
}

/// `connectRequest`: one of the environment's `/api/connect` routes with this client's own
/// credentials, failing with `message`, or `with_detail` naming the server's reason.
async fn connect_request(client: &ClientHandle, method: &'static str, path: &str, body: Option<Value>, message: &str, with_detail: &str) -> Result<Value, LinkError> {
    let reply = client.http_with_timeout(method, path.to_owned(), body, LINK_REQUEST_TIMEOUT);
    match reply.recv().await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(detail)) if !detail.is_empty() => Err(LinkError::new(t_with(with_detail, &[("detail", &detail)]))),
        _ => Err(LinkError::new(t(message))),
    }
}

/// What the install dialog asks the flow.
enum Install {
    Confirm(String, async_channel::Sender<bool>),
    Stage(String),
    Done,
}

/// `ensureRelayClientAvailable`: managed tunnels need the relay client; installing it asks first.
async fn ensure_relay_client(client: &ClientHandle, install: &async_channel::Sender<Install>) -> Result<(), LinkError> {
    let status = client
        .call_with_reply("cloud.getRelayClientStatus", json!({}))
        .recv()
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| LinkError::new(t("Could not check relay client availability.")))?;
    let unsupported = |status: &Value| {
        let field = |key: &str| status.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        LinkError::new(t_with(
            "T3 Code cannot install the relay client automatically on {platform}-{arch}.",
            &[("platform", &field("platform")), ("arch", &field("arch"))],
        ))
    };
    match status.get("status").and_then(Value::as_str) {
        Some("available") => return Ok(()),
        Some("unsupported") => return Err(unsupported(&status)),
        _ => {}
    }
    let version = status.get("version").and_then(Value::as_str).unwrap_or_default().to_owned();
    let (answer, confirmed) = async_channel::bounded(1);
    let _ = install.send(Install::Confirm(version, answer)).await;
    if !confirmed.recv().await.unwrap_or(false) {
        return Err(LinkError::new(t("Relay client installation was cancelled.")));
    }
    let items = client.stream("cloud.installRelayClient", json!({}));
    let mut last = None;
    let ended = loop {
        match items.recv().await {
            Ok(StreamItem::Item(event)) => {
                if let Some(stage) = event.get("stage").and_then(Value::as_str) {
                    let _ = install.send(Install::Stage(stage.to_owned())).await;
                }
                last = Some(event);
            }
            Ok(StreamItem::End(result)) => break result,
            Err(_) => break Err("closed".into()),
        }
    };
    let _ = install.send(Install::Done).await;
    if ended.is_err() {
        return Err(LinkError::new(t("Could not install the relay client.")));
    }
    let Some(done) = last.filter(|e| e.get("type").and_then(Value::as_str) == Some("complete")) else {
        return Err(LinkError::new(t("The relay client install completed without a final status.")));
    };
    let status = done.get("status").cloned().unwrap_or(Value::Null);
    match status.get("status").and_then(Value::as_str) {
        Some("available") => Ok(()),
        Some("unsupported") => Err(unsupported(&status)),
        _ => Err(LinkError::new(t("The relay client is still unavailable after installation."))),
    }
}

/// `linkEnvironmentToCloud`: the relay's challenge, signed by the environment, links it, and
/// the environment takes the relay configuration the link returned.
async fn link_to_cloud(
    client: &ClientHandle,
    relay: &Relay<'_>,
    token: &str,
    environment_id: &str,
    http_base: &str,
    managed: bool,
    install: &async_channel::Sender<Install>,
) -> Result<(), LinkError> {
    let provider_kind = if managed { "cloudflare_tunnel" } else { "manual" };
    if managed {
        ensure_relay_client(client, install).await?;
    }
    let challenge = relay.create_link_challenge(token, managed).await.map_err(|error| {
        LinkError::relay(
            t_with("{url} failed", &[("url", &format!("{}/v1/client/environment-link-challenges", relay.relay_url))]),
            &error,
            "create relay environment link challenge",
        )
    })?;
    let port = url::Url::parse(http_base).ok().and_then(|url| url.port_or_known_default()).unwrap_or(80);
    let proof = connect_request(
        client,
        "POST",
        "/api/connect/link-proof",
        Some(json!({
            "challenge": challenge.get("challenge"),
            "relayIssuer": relay.relay_url,
            "endpoint": {"httpBaseUrl": http_base, "wsBaseUrl": http_base.replacen("http", "ws", 1), "providerKind": provider_kind},
            "origin": {"localHttpHost": "127.0.0.1", "localHttpPort": port},
        })),
        "Could not obtain environment link proof.",
        "Could not obtain environment link proof: {detail}",
    )
    .await?;
    let link = relay.link_environment(token, proof, managed).await.map_err(|error| {
        LinkError::relay(
            t_with("{url} failed", &[("url", &format!("{}/v1/client/environment-links", relay.relay_url))]),
            &error,
            "link relay environment",
        )
    })?;
    if link.get("environmentId").and_then(Value::as_str) != Some(environment_id) {
        return Err(LinkError::new(t("Relay returned credentials for a different environment.")));
    }
    if link.pointer("/endpoint/providerKind").and_then(Value::as_str) != Some(provider_kind) {
        return Err(LinkError::new(t("Relay returned credentials for a different endpoint provider.")));
    }
    connect_request(
        client,
        "POST",
        "/api/connect/relay-config",
        Some(json!({
            "relayUrl": relay.relay_url,
            "relayIssuer": link.get("relayIssuer"),
            "cloudUserId": link.get("cloudUserId"),
            "environmentCredential": link.get("environmentCredential"),
            "cloudMintPublicKey": link.get("cloudMintPublicKey"),
            "endpointRuntime": link.get("endpointRuntime").cloned().unwrap_or(Value::Null),
        })),
        "Could not configure environment relay access.",
        "Could not configure environment relay access: {detail}",
    )
    .await
    .map(|_| ())
}

impl SettingsView {
    /// Whether T3 Connect's rows show here at all.
    fn cloud_link_shown(&self) -> bool {
        crate::environment::cloud::available()
            && (self.panes.access.can("relay:read") || self.panes.access.can("relay:write"))
    }

    /// Reads the link state now, and every 30 s while Sharing & access shows.
    pub(in crate::ui::settings) fn load_cloud_link(&mut self, cx: &mut Context<Self>) {
        if !crate::environment::cloud::available() || !self.panes.access.can("relay:read") || self.panes.access.cloud.loading {
            return;
        }
        self.panes.access.cloud.loading = true;
        let reply = self.stores.client.http_with_timeout("GET", "/api/connect/link-state", None, LINK_REQUEST_TIMEOUT);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                let cloud = &mut this.panes.access.cloud;
                cloud.loading = false;
                cloud.state = Some(result.map_err(|error| {
                    if error.is_empty() { t("Could not read T3 Connect link state.") } else { error }
                }));
                cx.notify();
            });
        })
        .detach();
        if self.panes.access.cloud.poll.is_none() {
            self.panes.access.cloud.poll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(LINK_STATE_REFRESH).await;
                    let showing = this
                        .update(cx, |this, cx| {
                            let showing = this.open && this.pane == super::super::Pane::Access;
                            if showing {
                                this.load_cloud_link(cx);
                            } else {
                                this.panes.access.cloud.poll = None;
                            }
                            showing
                        })
                        .unwrap_or(false);
                    if !showing {
                        return;
                    }
                }
            }));
        }
        cx.notify();
    }

    /// The access environment's own id: the primary's as it named itself.
    fn cloud_environment_id(&self, cx: &App) -> Option<String> {
        match self.access_environment(cx) {
            Some(env) if !env.is_primary() => Some(env.to_string()),
            _ => self.stores.environments.read(cx).primary_id.clone(),
        }
    }

    fn relay_provider_kind(&self, cx: &App) -> Option<String> {
        let id = self.cloud_environment_id(cx)?;
        let store = self.stores.environments.read(cx);
        let id = id.as_str();
        store
            .cloud
            .discovery
            .get(id)
            .map(|d| d.environment.provider_kind.clone())
            .filter(|kind| !kind.is_empty())
    }

    /// `managedCapabilityDenial(policy, "connect")`.
    fn connect_denial(&self, cx: &App) -> Option<String> {
        let raw = &self.stores.config.read(cx).config.raw;
        (raw.pointer("/managedPolicy/limits/connect") == Some(&json!(false))).then(|| {
            let organization = raw.pointer("/managedPolicy/organization").and_then(Value::as_str).unwrap_or("Your organization");
            t_with("{organization}'s policy does not allow T3 Connect.", &[("organization", organization)])
        })
    }

    /// `reportUpdateFailure`: the error under the row and a toast with the trace id to copy.
    fn report_cloud_failure(&mut self, error: LinkError, reason: Option<String>, cx: &mut Context<Self>) {
        let message = match &error.trace_id {
            Some(trace) => t_with("{message} Trace ID: {traceId}", &[("message", &error.message), ("traceId", trace)]),
            None => error.message.clone(),
        };
        self.panes.access.cloud.operation_error = Some(message);
        let mut toast = Toast::error(t("Could not update T3 Connect"))
            .description(reason.unwrap_or(error.message))
            .stacked()
            .hide_copy();
        if let Some(trace) = error.trace_id {
            toast = toast.action(t("Copy trace ID"), move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(trace.clone())));
        }
        self.stores.show_toast(toast, cx);
        cx.notify();
    }

    /// `reconcileCloudState`: links, relinks, unlinks or changes preferences so T3 Connect ends
    /// as `desired`. A failed change may have partly applied, so the state reloads either way.
    fn reconcile_cloud(&mut self, desired: Desired, success: (String, String), window: &mut Window, cx: &mut Context<Self>) {
        let cloud = &mut self.panes.access.cloud;
        if cloud.updating {
            return;
        }
        cloud.operation_error = None;
        cloud.tunnel_limit = None;
        if !self.panes.access.can("relay:read") || !self.panes.access.can("relay:write") {
            self.report_cloud_failure(LinkError::new(t("This connection needs permission to view and manage T3 Connect settings.")), None, cx);
            return;
        }
        let wants_link = desired.managed_tunnel || desired.publish;
        let state = self.panes.access.cloud.state.as_ref().and_then(|s| s.as_ref().ok()).cloned();
        if wants_link && state.is_none() {
            self.report_cloud_failure(LinkError::new(t("Wait until the current T3 Connect settings can be read.")), None, cx);
            return;
        }
        let Some(environment_id) = self.cloud_environment_id(cx) else {
            self.report_cloud_failure(LinkError::new(t("Choose an environment first.")), None, cx);
            return;
        };
        let provider_kind = self.relay_provider_kind(cx);
        let replaces = state
            .as_ref()
            .is_some_and(|s| change_replaces_link(s, provider_kind.as_deref(), desired.managed_tunnel, desired.publish));
        if wants_link && replaces && !self.panes.access.can("relay:configure") {
            self.report_cloud_failure(LinkError::new(t("This connection needs the relay configuration permission to configure T3 Connect.")), None, cx);
            return;
        }
        self.panes.access.cloud.updating = true;
        cx.notify();
        let client = self.stores.client.clone();
        let connect = client.connect_state();
        let http = client.http_client();
        let config = crate::environment::connect::config().cloned();
        // The environment signs a proof only for the loopback origin this request reaches it on.
        let local_base = crate::backend::http_base().filter(|_| self.access_environment(cx).is_none_or(|env| env.is_primary()));
        let origin = self.stores.client.origin();
        let (install_tx, install_rx) = async_channel::unbounded::<Install>();
        // The install dialog follows the flow: it asks, then shows the stages.
        let window_handle = window.window_handle();
        let stores = self.stores.clone();
        cx.spawn(async move |_, cx| {
            let mut dialog: Option<Entity<InstallDialog>> = None;
            while let Ok(step) = install_rx.recv().await {
                let _ = window_handle.update(cx, |_, window, cx| match step {
                    Install::Confirm(version, answer) => {
                        dialog = Some(InstallDialog::open(&stores, version, answer, window, cx));
                    }
                    Install::Stage(stage) => {
                        if let Some(dialog) = &dialog {
                            dialog.update(cx, |d, cx| {
                                d.stage = Some(stage);
                                cx.notify();
                            });
                        }
                    }
                    Install::Done => {
                        if dialog.take().is_some() {
                            overlay::close(window, cx);
                        }
                    }
                });
            }
        })
        .detach();
        let runner = client.clone();
        let flow = runner.spawn(async move {
            let Some(config) = config else {
                return (Err(LinkError::new(t("T3 Connect is not available in this build."))), None);
            };
            let token = session::clerk_token(&connect, &http).await;
            let http_base = match local_base {
                Some(base) => base,
                None => origin.recv().await.unwrap_or_default(),
            };
            let relay = Relay { connect: &connect, http: &http, relay_url: &config.relay_url };
            if !wants_link {
                let unlinked = connect_request(
                    &client,
                    "POST",
                    "/api/connect/unlink",
                    None,
                    "Could not unlink the environment from cloud.",
                    "Could not unlink the environment from cloud: {detail}",
                )
                .await;
                if let Err(error) = unlinked {
                    return (Err(error), None);
                }
                // Unlink needs no relay token; failed token reads must still allow it.
                if let Ok((token, _)) = &token
                    && let Err(error) = relay.unlink_environment(token, &environment_id).await
                {
                    return (
                        Err(LinkError::relay(
                            t("Disconnected locally, but T3 Connect did not confirm it removed this environment"),
                            &error,
                            "unlink relay environment",
                        )),
                        Some(t("Disconnected here, but T3 Connect still lists it. Remove it in Account.")),
                    );
                }
                return (Ok(()), None);
            }
            let token = match token {
                Ok((token, _)) => token,
                Err(failure) if failure.reason == crate::environment::Reason::SignedOut => {
                    return (Err(LinkError::new(t("Sign in to T3 Connect before enabling this."))), None);
                }
                Err(failure) => return (Err(LinkError::new(failure.detail)), None),
            };
            if replaces
                && let Err(error) = link_to_cloud(&client, &relay, &token, &environment_id, &http_base, desired.managed_tunnel, &install_tx).await
            {
                return (Err(error), None);
            }
            let mut preferences = json!({ "publishAgentActivity": desired.publish });
            if let Some(hold) = desired.hold_webhooks {
                preferences["holdWebhooksWhileOffline"] = json!(hold);
            }
            let result = connect_request(
                &client,
                "POST",
                "/api/connect/preferences",
                Some(preferences),
                "Could not update environment cloud preferences.",
                "Could not update environment cloud preferences: {detail}",
            )
            .await
            .map(|_| ());
            (result, None)
        });
        cx.spawn(async move |this, cx| {
            let (result, reason) = flow.recv().await.unwrap_or((Err(LinkError::new(t("Could not update T3 Connect access."))), None));
            let _ = this.update(cx, |this, cx| {
                this.panes.access.cloud.updating = false;
                // Any link attempt can change the account's tunnel count.
                this.stores.refresh_tunnel_usage(cx);
                this.stores.refresh_relay_discovery(cx);
                match result {
                    Ok(()) => {
                        let (title, description) = success;
                        this.stores.show_toast(Toast::success(title).description(description), cx);
                    }
                    // The caller shows an upgrade prompt instead of an error.
                    Err(LinkError { tunnel_limit: Some(limit), .. }) => {
                        this.panes.access.cloud.tunnel_limit = Some(limit);
                        this.panes.access.cloud.used_at_refusal = None;
                    }
                    Err(error) => this.report_cloud_failure(error, reason, cx),
                }
                this.load_cloud_link(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// `CloudLinkRow` and `ConfiguredCloudLinkRow`: the rows in this machine's card.
    pub(in crate::ui::settings) fn render_cloud_link(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.cloud_link_shown() {
            return Vec::new();
        }
        let access = &self.panes.access;
        if !access.can("relay:read") {
            return vec![kit::row("t3-connect", "T3 Connect")
                .desc(t("To edit these settings, pair this connection with both View relay and Manage relay permissions."))
                .into_any_element()];
        }
        if access.cloud.state.is_none() && !access.cloud.loading {
            self.load_cloud_link(cx);
        }
        let theme = cx.theme().clone();
        let access = &self.panes.access;
        let can_manage = access.can("relay:write");
        let can_configure = access.can("relay:configure");
        let can_write_access = access.can("access:write");
        let cloud = &access.cloud;
        let state = cloud.state.as_ref().and_then(|s| s.as_ref().ok()).cloned();
        let state_error = cloud.state.as_ref().and_then(|s| s.as_ref().err()).cloned();
        let provider_kind = self.relay_provider_kind(cx);
        let active = state.as_ref().is_some_and(|s| managed_tunnel_active(s, provider_kind.as_deref()));
        let out_of_sync = state.as_ref().is_some_and(|s| !active && managed_tunnel_active(s, None));
        let publish = state.as_ref().and_then(|s| flag(s, "publishAgentActivity")).unwrap_or(false);
        let hold = state.as_ref().and_then(|s| flag(s, "holdWebhooksWhileOffline")).unwrap_or(false);
        let revoked = state.as_ref().and_then(|s| flag(s, "linkRevoked")).unwrap_or(false);
        let signed_out = !self.stores.environments.read(cx).cloud.signed_in();
        let denial = self.connect_denial(cx);
        // `useT3ConnectTurnOn`: unknown while loading and on older servers, which link here.
        let linkable_here = state.as_ref().and_then(|s| flag(s, "linkableHere")).unwrap_or(true);
        let turn_on_here = denial.is_none() && linkable_here && can_manage && can_configure;
        let show_switch = denial.is_some() || turn_on_here || active;
        let busy = cloud.updating;
        let switch_disabled = !can_manage || signed_out || state.is_none() || cloud.loading && state.is_none() || busy;
        let no_permission = (!can_manage).then(|| t("Your session does not have permission to manage T3 Connect access."));
        let configure_reason = t("This connection needs the relay configuration permission to configure T3 Connect.");
        let needs_configure = |managed: bool, publish: bool| {
            !can_configure && state.as_ref().is_some_and(|s| change_replaces_link(s, provider_kind.as_deref(), managed, publish))
        };
        let tunnel_needs_configure = needs_configure(!active, publish);
        let publish_needs_configure = needs_configure(active, !publish);
        let view = cx.entity().downgrade();
        let switch = |id: &'static str, checked: bool, disabled: bool, reason: Option<String>, on: OnToggle, cx: &mut Context<Self>| {
            let control = kit::switch(id, checked, !disabled, move |value, window, cx| on(value, window, cx), cx);
            match reason {
                Some(reason) => div().id(SharedString::from(format!("{id}-tip"))).tooltip(tip(reason)).child(control).into_any_element(),
                None => control.into_any_element(),
            }
        };
        let sign_in_stores = self.stores.clone();
        let sign_in = |cx: &mut Context<Self>| {
            let stores = sign_in_stores.clone();
            super::super::panes::sm_outline("t3-connect-sign-in-row", jsx("Sign in"), true, cx)
                .on_click(move |_, window, cx| super::super::more::connect_sign_in(&stores, window, cx))
                .into_any_element()
        };
        let mut rows = Vec::new();
        if show_switch {
            let description = if let (Some(denial), false) = (&denial, active) {
                denial.clone()
            } else if signed_out {
                t("Sign in to make this environment available to your other devices through T3 Connect.")
            } else if revoked {
                t("This environment was removed from T3 Connect. Turn it on to link it again.")
            } else if active {
                match state.as_ref().and_then(|s| s.pointer("/reachability/status")).and_then(Value::as_str) {
                    Some("unreachable") => t("T3 Connect is on, but other devices cannot reach this environment."),
                    Some("reachable") => t("This environment is available to your other devices through T3 Connect."),
                    _ => t("T3 Connect is on. Reachability has not been checked yet."),
                }
            } else if out_of_sync {
                t("T3 Connect is out of sync. This environment is linked only to publish agent activity, so other devices cannot connect. Turn T3 Connect on to repair it.")
            } else {
                t("Make this environment available to your other devices through T3 Connect.")
            };
            let reachability = active.then(|| state.as_ref().and_then(|s| s.get("reachability")).cloned()).flatten();
            let status: Option<AnyElement> = match (&cloud.operation_error, &state_error, &reachability) {
                (Some(error), _, _) | (None, Some(error), _) => Some(div().text_color(theme.danger).child(error.clone()).into_any_element()),
                (None, None, Some(r)) if r.get("status").and_then(Value::as_str) == Some("reachable") => {
                    Some(div().child(reachable_text(r)).into_any_element())
                }
                (None, None, Some(r)) if r.get("status").and_then(Value::as_str) == Some("unreachable") => {
                    let field = |key: &str| r.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
                    let text = [field("reason"), field("hint"), field("fix").map(|fix| t_with("Fix: {fix}", &[("fix", &fix)]))]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let url = reachability_help_url(&field("cause").unwrap_or_default());
                    Some(
                        h_flex()
                            .flex_wrap()
                            .gap_1()
                            .text_color(theme.danger)
                            .child(text)
                            .child(
                                div()
                                    .id("t3-connect-more-info")
                                    .underline()
                                    .cursor_pointer()
                                    .child(jsx("More info"))
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                            .into_any_element(),
                    )
                }
                _ => None,
            };
            let control = if signed_out {
                sign_in(cx)
            } else {
                let view = view.clone();
                switch(
                    "t3-connect-switch",
                    active,
                    switch_disabled || tunnel_needs_configure,
                    no_permission.clone().or(tunnel_needs_configure.then(|| configure_reason.clone())),
                    Box::new(move |enabled, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            let success = if enabled {
                                (t("T3 Connect linked"), t("This environment is available through T3 Connect."))
                            } else if publish {
                                (t("T3 Connect tunnel disabled"), t("The managed tunnel was removed. Agent activity publishing stays on."))
                            } else {
                                (t("T3 Connect unlinked"), t("This environment is no longer available through T3 Connect."))
                            };
                            this.reconcile_cloud(Desired { managed_tunnel: enabled, publish, hold_webhooks: None }, success, window, cx);
                        });
                    }),
                    cx,
                )
            };
            let mut row = kit::row("t3-connect", "T3 Connect").desc(description).control(control);
            if let Some(status) = status {
                row = row.status(status);
            }
            if !signed_out && denial.is_none() {
                row = row.children(self.render_tunnel_usage(cx));
            }
            rows.push(row.into_any_element());
        } else if revoked {
            rows.push(
                kit::row("t3-connect", "T3 Connect")
                    .desc(t("This environment was removed from T3 Connect. Run `t3 connect link` on the host to link it again."))
                    .into_any_element(),
            );
        } else {
            rows.push(
                kit::row("t3-connect", "T3 Connect")
                    .desc(t("Run `t3 connect link` on the host, then restart T3 Code there."))
                    .into_any_element(),
            );
        }
        if !(signed_out && show_switch) {
            let control = if signed_out {
                sign_in(cx)
            } else {
                let view = view.clone();
                switch(
                    "publish-agent-activity",
                    publish,
                    switch_disabled || publish_needs_configure,
                    no_permission.clone().or(publish_needs_configure.then(|| configure_reason.clone())),
                    Box::new(move |enabled, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            let success = if enabled {
                                (t("Agent activity enabled"), t("This environment publishes agent activity to your mobile clients."))
                            } else {
                                (t("Agent activity disabled"), t("This environment will stop publishing agent activity."))
                            };
                            this.reconcile_cloud(Desired { managed_tunnel: active, publish: enabled, hold_webhooks: None }, success, window, cx);
                        });
                    }),
                    cx,
                )
            };
            rows.push(
                kit::row("publish-agent-activity", t("Publish agent activity"))
                    .desc(t(if signed_out {
                        "Sign in to send activity to mobile notifications and Live Activities."
                    } else {
                        "Send activity to mobile notifications and Live Activities without T3 Connect."
                    }))
                    .control(control)
                    .into_any_element(),
            );
        }
        if active && !signed_out {
            let view = view.clone();
            rows.push(
                kit::row("hold-webhooks", t("Hold webhooks while offline"))
                    .desc(t("Keep webhook requests for up to 24 hours while this environment is offline, then deliver them. Off: T3 Connect only forwards requests and stores nothing."))
                    .control(switch(
                        "hold-webhooks",
                        hold,
                        switch_disabled,
                        no_permission.clone(),
                        Box::new(move |enabled, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                let success = if enabled {
                                    (t("Webhooks held while offline"), t("T3 Connect keeps webhook requests for up to 24 hours while this environment is offline."))
                                } else {
                                    (t("Webhooks no longer held"), t("Requests to an offline environment now fail. Anything already held is still delivered."))
                                };
                                this.reconcile_cloud(Desired { managed_tunnel: active, publish, hold_webhooks: Some(enabled) }, success, window, cx);
                            });
                        }),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        // Older servers have no device approval setting, so the row stays hidden there.
        let approval = self.stores.config.read(cx).config.settings.get("requireConnectDeviceApproval").and_then(Value::as_bool);
        if let (true, Some(required)) = (active, approval) {
            let stores = self.stores.clone();
            rows.push(
                kit::row("connect-device-approval", t("Require approval for new devices"))
                    .desc(t("Devices that sign in to your T3 Connect account wait until someone already connected here approves them."))
                    .control(switch(
                        "connect-device-approval",
                        required,
                        !can_write_access,
                        (!can_write_access).then(|| t("Your session does not have permission to manage access.")),
                        Box::new(move |enabled, _, _| patch(&stores, json!({ "requireConnectDeviceApproval": enabled }))),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        rows
    }

    /// `T3ConnectTunnelUsage`: the meter, and the upgrade prompt after the relay refused a
    /// tunnel at the cap.
    fn render_tunnel_usage(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.stores.ensure_tunnel_usage(cx);
        let signed_in = self.stores.environments.read(cx).cloud.signed_in();
        let usage = self.stores.environments.read(cx).account.tunnel_usage(signed_in);
        let cloud = &mut self.panes.access.cloud;
        match cloud.tunnel_limit {
            None => cloud.used_at_refusal = None,
            Some(_) if cloud.used_at_refusal.is_none() => cloud.used_at_refusal = usage.used,
            _ => {}
        }
        // The relay counts tunnels still being set up, so only a freed tunnel or a higher cap
        // clears the alert, not a meter that merely shows room.
        let limit_alert = cloud.tunnel_limit.is_some_and(|refused| {
            !(cloud.used_at_refusal.zip(usage.used).is_some_and(|(at, now)| now < at))
                && !usage.limit.is_some_and(|limit| limit > refused)
        });
        let stores = self.stores.clone();
        let open_page = move |page: super::super::more::AccountPage| {
            let stores = stores.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| super::super::more::open_account_page(&stores, page, window, cx)
        };
        let meter = match (usage.used, usage.limit) {
            (Some(used), Some(limit)) => {
                let action = (!limit_alert)
                    .then(|| match usage.upgrade {
                        Some(_) => Some(inline_button("get-more-tunnels", jsx("Get more tunnels"), open_page(super::super::more::AccountPage::T3Chat))),
                        None if used as u32 >= limit => Some(inline_button("manage-tunnels", jsx("Manage tunnels"), open_page(super::super::more::AccountPage::T3Connect))),
                        None => None,
                    })
                    .flatten();
                Some(super::super::more::tunnel_meter(used, limit, action, cx).into_any_element())
            }
            _ if usage.loading => Some(
                v_flex()
                    .max_w(px(384.))
                    .gap(px(6.))
                    .child(h_flex().h(px(16.)).items_center().child(div().h(px(12.)).w(px(128.)).rounded_full().bg(cx.theme().muted)))
                    .child(div().h(px(6.)).w_full().rounded_full().bg(cx.theme().muted))
                    .into_any_element(),
            ),
            _ => None,
        };
        if meter.is_none() && !limit_alert {
            return None;
        }
        let alert = limit_alert.then(|| self.render_tunnel_limit_alert(usage.upgrade, cx));
        Some(v_flex().gap_3().pb_3().children(meter).children(alert).into_any_element())
    }

    /// `TunnelLimitAlert`.
    fn render_tunnel_limit_alert(&self, upgrade: Option<crate::environment::account::Upgrade>, cx: &mut Context<Self>) -> AnyElement {
        use crate::environment::account::Upgrade;
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let stores = self.stores.clone();
        let action = match upgrade {
            Some(Upgrade::Link) => Some(
                super::super::panes::sm_button("tunnel-link-t3chat", jsx("Link T3 Chat"), Variant::Primary, true, cx)
                    .on_click(move |_, window, cx| super::super::more::open_account_page(&stores, super::super::more::AccountPage::T3Chat, window, cx))
                    .into_any_element(),
            ),
            Some(Upgrade::Pro | Upgrade::Premier) => Some(
                super::super::panes::sm_button("tunnel-upgrade", jsx("Upgrade on T3 Chat"), Variant::Primary, true, cx)
                    .on_click(|_, _, cx| cx.open_url(super::super::more::T3CHAT_SUBSCRIPTION_URL))
                    .into_any_element(),
            ),
            None => Some(
                super::super::panes::sm_button("tunnel-manage", jsx("Manage tunnels"), Variant::Outline, true, cx)
                    .on_click(move |_, window, cx| super::super::more::open_account_page(&stores, super::super::more::AccountPage::T3Connect, window, cx))
                    .into_any_element(),
            ),
        };
        let description = t(match upgrade {
            Some(Upgrade::Link) => "Switch to Tailscale or get more tunnels by linking your T3 Chat sub (sorry!)",
            Some(_) => "Switch to Tailscale or get more tunnels by upgrading your T3 Chat sub (sorry!)",
            None => "Switch to Tailscale or deregister an environment you no longer use (sorry!)",
        });
        h_flex()
            .items_start()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(extra.warning.opacity(0.32))
            .bg(extra.warning.opacity(0.04))
            .px_3p5()
            .py_3()
            .child(lucide(Lucide::TriangleAlert).size(px(16.)).flex_none().text_color(extra.warning))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(jsx("You're out of tunnels (they cost us money).")))
                    .child(div().tw_sm().text_color(theme.muted_foreground).child(description)),
            )
            .children(action)
            .into_any_element()
    }
}

/// `InlineButton`: an underlined text button inside a line.
fn inline_button(id: &'static str, label: String, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    div()
        .id(id)
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .underline()
        .cursor_pointer()
        .child(label)
        .on_click(on_click)
        .into_any_element()
}

/// `RelayClientInstallDialog`: asks to install the relay client, then shows its stages.
pub(crate) struct InstallDialog {
    version: String,
    answer: Option<async_channel::Sender<bool>>,
    stage: Option<String>,
    focus: FocusHandle,
}

const INSTALL_STEPS: [(&str, &str); 7] = [
    ("checking", "Checking current installation"),
    ("waiting_for_lock", "Waiting for installer"),
    ("downloading", "Downloading relay client"),
    ("verifying", "Verifying download"),
    ("installing", "Installing relay client"),
    ("validating", "Validating executable"),
    ("activating", "Activating installation"),
];

impl InstallDialog {
    fn open(_stores: &Stores, version: String, answer: async_channel::Sender<bool>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let dialog = cx.new(|cx| Self {
            version,
            answer: Some(answer),
            stage: None,
            focus: cx.focus_handle(),
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.clone().into(), &focus, window, cx);
        dialog
    }

    fn respond(&mut self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(answer) = self.answer.take() else { return };
        let _ = answer.try_send(confirmed);
        if confirmed {
            self.stage = Some("checking".into());
            cx.notify();
        } else {
            overlay::close(window, cx);
        }
    }
}

impl Render for InstallDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let installing = self.answer.is_none();
        let active = self
            .stage
            .as_deref()
            .and_then(|stage| INSTALL_STEPS.iter().position(|(s, _)| *s == stage));
        let body = if installing {
            let step = active.unwrap_or(0);
            v_flex()
                .gap(px(10.))
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .tw_sm()
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(t(INSTALL_STEPS[step].1)))
                        .child(div().flex_none().text_color(theme.muted_foreground).child(t_with(
                            "{step} of {total}",
                            &[("step", &crate::i18n::number(step + 1)), ("total", &crate::i18n::number(INSTALL_STEPS.len()))],
                        ))),
                )
                .child(
                    div()
                        .h(px(8.))
                        .w_full()
                        .rounded_full()
                        .bg(theme.muted)
                        .child(div().h_full().rounded_full().bg(theme.primary).w(relative((step + 1) as f32 / INSTALL_STEPS.len() as f32))),
                )
                .child(div().tw_xs().text_color(theme.muted_foreground).child(jsx("Keep T3 Code open while the relay client is installed.")))
        } else {
            v_flex()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border.opacity(0.7))
                .bg(theme.muted.opacity(0.35))
                .p_3()
                .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(jsx("Managed relay client")))
                .child(div().mt_1().tw_sm().text_color(theme.muted_foreground).child(crate::i18n::t_text(
                    "T3 Code will download and install version {1} locally.",
                    &[&self.version],
                    None,
                )))
        };
        let mut popup = dialog::popup("relay-install-popup", 448., cx)
            .child(
                v_flex()
                    .gap_2()
                    .p_6()
                    .child(
                        div()
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.border.opacity(0.7))
                            .bg(theme.muted.opacity(0.6))
                            .child(lucide(Lucide::Download).size(px(18.)).text_color(theme.muted_foreground)),
                    )
                    .child(div().tw(20., 27.5).font_weight(FontWeight::SEMIBOLD).child(t(if installing {
                        "Installing relay client"
                    } else {
                        "Install relay client?"
                    })))
                    .child(div().tw_sm().text_color(theme.muted_foreground).child(t(if installing {
                        "T3 Code is preparing this environment for secure access through T3 Connect."
                    } else {
                        "T3 Code needs the relay client to make this environment available through T3 Connect."
                    }))),
            )
            .child(div().px_6().pb_6().child(body));
        if !installing {
            popup = popup
                .child(
                    dialog::footer(cx)
                        .child(
                            dialog::button("relay-install-cancel", None, jsx("Cancel"), Variant::Outline, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.respond(false, window, cx))),
                        )
                        .child(
                            dialog::button("relay-install-confirm", None, jsx("Download and install"), Variant::Primary, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.respond(true, window, cx))),
                        ),
                )
                .child(
                    dialog::close_button("relay-install-close", cx)
                        .on_click(cx.listener(|this, _, window, cx| this.respond(false, window, cx))),
                );
        }
        dialog::overlay("relay-install-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !installing {
                    cx.stop_propagation();
                    this.respond(false, window, cx);
                }
            }))
            .child(popup)
    }
}

#[cfg(test)]
mod tests {
    use super::{change_replaces_link, managed_tunnel_active, reachability_help_url, reachable_text};
    use serde_json::json;

    #[test]
    fn the_managed_tunnel_is_on_only_where_discovery_agrees() {
        let linked = json!({"linked": true, "publishAgentActivity": false});
        assert!(managed_tunnel_active(&linked, None));
        assert!(managed_tunnel_active(&linked, Some("cloudflare_tunnel")));
        assert!(!managed_tunnel_active(&linked, Some("manual")), "a publish-only link");
        assert!(!managed_tunnel_active(&json!({"linked": true, "linkRevoked": true}), None));
        assert!(!managed_tunnel_active(&json!({"linked": true, "managedTunnelActive": false}), None));
    }

    #[test]
    fn only_a_new_or_different_link_needs_relay_configuration() {
        let off = json!({"linked": false});
        assert!(change_replaces_link(&off, None, true, false));
        assert!(!change_replaces_link(&off, None, false, false), "unlinking never relinks");
        let managed = json!({"linked": true, "managedTunnelActive": true});
        assert!(!change_replaces_link(&managed, None, true, true), "a preference on the same link");
        assert!(change_replaces_link(&managed, None, false, true), "publish-only replaces the tunnel");
        assert_eq!(
            reachable_text(&json!({"status": "reachable", "readyConnections": 4, "protocol": "quic"})),
            "Tunnel connected · 4 connections · QUIC"
        );
        assert_eq!(reachable_text(&json!({"readyConnections": 1, "protocol": null})), "Tunnel connected · 1 connection");
        assert!(reachability_help_url("edge_unreachable").ends_with("#port-7844-is-blocked-on-the-host"));
    }
}
