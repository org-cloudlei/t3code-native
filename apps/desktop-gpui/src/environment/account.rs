//! The T3 Connect account as its pages and the tunnel meter read it (`cloud/managedRelayState.ts`,
//! `relay/managedRelayState.ts`): the environments registered to it, its mobile clients, its T3
//! Chat link and the tunnel cap that follows from it, and the commands that change them.

use super::connect::relay::{Relay, RelayEnvironment, RelayError, map_relay_error};
use super::connect::session;
use crate::state::Stores;
use futures_util::future::BoxFuture;
use gpui_kit::*;
use serde_json::Value;

/// `DEFAULT_MANAGED_TUNNEL_LIMIT`.
pub const DEFAULT_TUNNEL_LIMIT: u32 = 3;
/// `T3CHAT_PLAN_TUNNEL_LIMITS`.
pub const PRO_TUNNELS: u32 = 10;
pub const PREMIER_TUNNELS: u32 = 100;

/// `ManagedRelaySnapshotState`: the last answer kept while a refresh runs.
#[derive(Clone, Debug)]
pub struct Query<T> {
    pub data: Option<T>,
    pub error: Option<String>,
    pub trace_id: Option<String>,
    pub pending: bool,
    /// Whether anything was asked yet, so the first open loads.
    pub asked: bool,
}

impl<T> Default for Query<T> {
    fn default() -> Self {
        Self {
            data: None,
            error: None,
            trace_id: None,
            pending: false,
            asked: false,
        }
    }
}

impl<T> Query<T> {
    /// `firstLoad`: nothing to show yet while the first answer is out.
    pub fn first_load(&self) -> bool {
        self.data.is_none() && (self.pending || !self.asked)
    }
}

/// `ManagedTunnelUpgrade`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upgrade {
    Link,
    Pro,
    Premier,
}

#[derive(Default)]
pub struct Account {
    pub environments: Query<Vec<RelayEnvironment>>,
    pub devices: Query<Vec<Value>>,
    pub t3chat: Query<Value>,
    /// Kept so a browser that did not open still leaves the user a link to confirm at.
    pub t3chat_link_url: Option<String>,
    pub t3chat_pending: Option<&'static str>,
    /// The environment being deregistered.
    pub deregistering: Option<String>,
}

/// `managedTunnelCap`: a manual override is exact, otherwise the T3 Chat plan raises the default.
pub fn tunnel_cap(t3chat: &Value) -> (u32, Option<Upgrade>) {
    if let Some(limit) = t3chat.get("maxTunnelsOverride").and_then(Value::as_u64) {
        return (limit as u32, None);
    }
    if t3chat.get("available").and_then(Value::as_bool) != Some(true) {
        return (DEFAULT_TUNNEL_LIMIT, None);
    }
    match t3chat.pointer("/link/plan").and_then(Value::as_str) {
        Some("premier") => (PREMIER_TUNNELS, None),
        Some("pro") => (PRO_TUNNELS, Some(Upgrade::Premier)),
        Some(_) => (DEFAULT_TUNNEL_LIMIT, Some(Upgrade::Pro)),
        None => (DEFAULT_TUNNEL_LIMIT, Some(Upgrade::Link)),
    }
}

/// `useManagedTunnelUsage`: managed tunnels on the account and its cap.
pub struct TunnelUsage {
    pub used: Option<usize>,
    pub limit: Option<u32>,
    pub upgrade: Option<Upgrade>,
    pub loading: bool,
}

impl Account {
    pub fn tunnel_usage(&self, signed_in: bool) -> TunnelUsage {
        let used = signed_in
            .then_some(self.environments.data.as_ref())
            .flatten()
            .map(|environments| environments.iter().filter(|e| e.provider_kind == "cloudflare_tunnel").count());
        let cap = signed_in.then(|| self.t3chat.data.as_ref().map(tunnel_cap)).flatten();
        TunnelUsage {
            used,
            limit: cap.map(|(limit, _)| limit),
            upgrade: cap.and_then(|(_, upgrade)| upgrade),
            loading: signed_in && (self.environments.data.is_none() && self.environments.pending || self.t3chat.data.is_none() && self.t3chat.pending),
        }
    }
}

/// A relay failure as the pages show it: its text and the trace id to copy.
pub struct RelayFailure {
    pub message: String,
    pub trace_id: Option<String>,
}

fn relay_failure(error: &RelayError, action: &str) -> RelayFailure {
    let failure = map_relay_error(error, action);
    RelayFailure {
        message: failure.detail,
        trace_id: failure.trace_id,
    }
}

impl Stores {
    /// Runs `call` with the account's Clerk token on the client's runtime.
    pub(crate) fn relay_call<T: Send + 'static>(
        &self,
        action: &'static str,
        call: impl for<'a> FnOnce(&'a Relay<'a>, &'a str) -> BoxFuture<'a, Result<T, RelayError>> + Send + 'static,
    ) -> async_channel::Receiver<Result<T, RelayFailure>> {
        let config = super::connect::config().cloned();
        let connect = self.client.connect_state();
        let http = self.client.http_client();
        self.client.spawn(async move {
            let Some(config) = config else {
                return Err(RelayFailure { message: crate::i18n::t("T3 Connect is not available in this build."), trace_id: None });
            };
            let (token, _) = session::clerk_token(&connect, &http)
                .await
                .map_err(|failure| RelayFailure { message: failure.detail, trace_id: failure.trace_id })?;
            let relay = Relay {
                connect: &connect,
                http: &http,
                relay_url: &config.relay_url,
            };
            call(&relay, &token).await.map_err(|error| relay_failure(&error, action))
        })
    }

    fn account(&self, cx: &mut App, update: impl FnOnce(&mut Account)) {
        self.environments.update(cx, |store, cx| {
            update(&mut store.account);
            cx.notify();
        });
    }

    /// `managedRelayQueryManager.refreshEnvironments`.
    pub fn refresh_account_environments(&self, cx: &mut App) {
        if !self.environments.read(cx).cloud.signed_in() {
            return;
        }
        self.account(cx, |account| {
            account.environments.pending = true;
            account.environments.asked = true;
        });
        let reply = self.relay_call("list relay-managed environments", |relay, token| Box::pin(relay.list_environments(token)));
        let stores = self.clone();
        cx.spawn(async move |cx| {
            let result = reply.recv().await.ok();
            cx.update(|cx| {
                stores.account(cx, |account| {
                    let query = &mut account.environments;
                    query.pending = false;
                    match result {
                        Some(Ok(environments)) => {
                            query.data = Some(environments);
                            query.error = None;
                            query.trace_id = None;
                        }
                        Some(Err(failure)) => {
                            query.error = Some(failure.message);
                            query.trace_id = failure.trace_id;
                        }
                        None => {}
                    }
                })
            });
        })
        .detach();
    }

    /// `managedRelayQueryManager.refreshDevices`.
    pub fn refresh_account_devices(&self, cx: &mut App) {
        if !self.environments.read(cx).cloud.signed_in() {
            return;
        }
        self.account(cx, |account| {
            account.devices.pending = true;
            account.devices.asked = true;
        });
        let reply = self.relay_call("list relay client devices", |relay, token| Box::pin(relay.list_devices(token)));
        let stores = self.clone();
        cx.spawn(async move |cx| {
            let result = reply.recv().await.ok();
            cx.update(|cx| {
                stores.account(cx, |account| {
                    let query = &mut account.devices;
                    query.pending = false;
                    match result {
                        Some(Ok(devices)) => {
                            query.data = Some(devices);
                            query.error = None;
                        }
                        Some(Err(failure)) => {
                            query.error = Some(failure.message);
                            query.trace_id = failure.trace_id;
                        }
                        None => {}
                    }
                })
            });
        })
        .detach();
    }

    /// `managedRelayQueryManager.refreshT3ChatLink`.
    pub fn refresh_t3chat_link(&self, cx: &mut App) {
        if !self.environments.read(cx).cloud.signed_in() {
            return;
        }
        self.account(cx, |account| {
            account.t3chat.pending = true;
            account.t3chat.asked = true;
        });
        let reply = self.relay_call("get T3 Chat link", |relay, token| Box::pin(relay.t3chat_link(token)));
        let stores = self.clone();
        cx.spawn(async move |cx| {
            let result = reply.recv().await.ok();
            cx.update(|cx| {
                stores.account(cx, |account| {
                    let query = &mut account.t3chat;
                    query.pending = false;
                    match result {
                        Some(Ok(link)) => {
                            query.data = Some(link);
                            query.error = None;
                        }
                        Some(Err(failure)) => {
                            query.error = Some(failure.message);
                            query.trace_id = failure.trace_id;
                        }
                        None => {}
                    }
                })
            });
        })
        .detach();
    }

    /// `refreshManagedTunnelUsage`: after a tunnel changes.
    pub fn refresh_tunnel_usage(&self, cx: &mut App) {
        self.refresh_account_environments(cx);
        self.refresh_t3chat_link(cx);
    }

    /// Loads what has not been asked for yet, as the pages and the meter mount.
    pub fn ensure_tunnel_usage(&self, cx: &mut App) {
        let (environments, t3chat) = {
            let account = &self.environments.read(cx).account;
            (account.environments.asked, account.t3chat.asked)
        };
        if !environments {
            self.refresh_account_environments(cx);
        }
        if !t3chat {
            self.refresh_t3chat_link(cx);
        }
    }

    /// `useT3ChatLink().link`: opens t3.chat, where the user confirms the link.
    pub fn link_t3chat(&self, cx: &mut App) {
        if self.environments.read(cx).account.t3chat_pending.is_some() {
            return;
        }
        self.account(cx, |account| account.t3chat_pending = Some("link"));
        let reply = self.relay_call("create T3 Chat link request", |relay, token| Box::pin(relay.create_t3chat_link_request(token)));
        let stores = self.clone();
        cx.spawn(async move |cx| {
            let result = reply.recv().await.ok();
            cx.update(|cx| {
                match result {
                    Some(Ok(url)) => {
                        cx.open_url(&url);
                        stores.account(cx, |account| account.t3chat_link_url = Some(url));
                    }
                    Some(Err(failure)) => stores.relay_failure_toast(crate::i18n::t("Could not start linking"), failure, cx),
                    None => {}
                }
                stores.account(cx, |account| account.t3chat_pending = None);
            });
        })
        .detach();
    }

    /// `useT3ChatLink().unlink`.
    pub fn unlink_t3chat(&self, cx: &mut App) {
        if self.environments.read(cx).account.t3chat_pending.is_some() {
            return;
        }
        self.account(cx, |account| account.t3chat_pending = Some("unlink"));
        let reply = self.relay_call("unlink T3 Chat", |relay, token| Box::pin(relay.unlink_t3chat(token)));
        let stores = self.clone();
        cx.spawn(async move |cx| {
            let result = reply.recv().await.ok();
            cx.update(|cx| {
                match result {
                    Some(Ok(())) => {
                        stores.account(cx, |account| account.t3chat_link_url = None);
                        stores.refresh_t3chat_link(cx);
                    }
                    Some(Err(failure)) => stores.relay_failure_toast(crate::i18n::t("Could not unlink T3 Chat"), failure, cx),
                    None => {}
                }
                stores.account(cx, |account| account.t3chat_pending = None);
            });
        })
        .detach();
    }

    /// An error toast with the relay's words and, when it sent one, a trace id to copy.
    pub fn relay_failure_toast(&self, title: String, failure: RelayFailure, cx: &mut App) {
        let mut toast = crate::model::toast::Toast::error(title).description(failure.message);
        if let Some(trace) = failure.trace_id {
            toast = toast.hide_copy().action(crate::i18n::t("Copy trace ID"), move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(trace.clone()));
            });
        }
        self.show_toast(toast, cx);
    }

    /// `deregisterManagedRelayEnvironment`: removes the environment from the account. The
    /// relay may have removed it before failing, so the list reloads either way.
    pub fn deregister_environment(&self, environment: &RelayEnvironment, cx: &mut App) {
        if self.environments.read(cx).account.deregistering.is_some() {
            return;
        }
        let id = environment.environment_id.clone();
        self.account(cx, |account| account.deregistering = Some(id.clone()));
        let removed = environment.clone();
        let reply = self.relay_call("unlink relay environment", move |relay, token| Box::pin(async move { relay.unlink_environment(token, &id).await }));
        let stores = self.clone();
        cx.spawn(async move |cx| {
            let result = reply.recv().await.ok();
            cx.update(|cx| {
                stores.account(cx, |account| account.deregistering = None);
                match result {
                    Some(Ok(())) => {
                        stores.account(cx, |account| {
                            if let Some(environments) = &mut account.environments.data {
                                environments.retain(|e| e.environment_id != removed.environment_id || e.linked_at != removed.linked_at);
                            }
                        });
                        stores.refresh_account_environments(cx);
                        stores.refresh_relay_discovery(cx);
                        stores.show_toast(
                            crate::model::toast::Toast::success(crate::i18n::t("Server deregistered"))
                                .description(crate::i18n::t("T3 Connect access was revoked and a host space is now available.")),
                            cx,
                        );
                    }
                    Some(Err(failure)) => {
                        stores.refresh_account_environments(cx);
                        stores.relay_failure_toast(crate::i18n::t("Could not deregister server"), failure, cx);
                    }
                    None => {}
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Upgrade, tunnel_cap};
    use serde_json::json;

    #[test]
    fn the_cap_follows_the_override_then_the_t3_chat_plan() {
        assert_eq!(tunnel_cap(&json!({"available": true, "link": null, "maxTunnelsOverride": 7})), (7, None));
        assert_eq!(tunnel_cap(&json!({"available": false, "link": null})), (3, None));
        assert_eq!(tunnel_cap(&json!({"available": true, "link": null})), (3, Some(Upgrade::Link)));
        assert_eq!(tunnel_cap(&json!({"available": true, "link": {"email": "a", "plan": "free"}})), (3, Some(Upgrade::Pro)));
        assert_eq!(tunnel_cap(&json!({"available": true, "link": {"email": "a", "plan": "pro"}})), (10, Some(Upgrade::Premier)));
        assert_eq!(tunnel_cap(&json!({"available": true, "link": {"email": "a", "plan": "premier"}})), (100, None));
    }
}
