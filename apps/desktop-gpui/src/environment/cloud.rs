//! T3 Connect as the UI sees it: the signed-in account, the account's linked environments the
//! relay lists (`relay/discovery.ts`), and the commands that sign in and out
//! (`cloud/managedAuth.tsx`) and connect a listed environment (`CloudEnvironmentConnectList.tsx`).

use super::EnvId;
use super::catalog::{SavedEnvironment, SavedRoute};
use super::connect::relay::{Relay, RelayEnvironment, RelayStatus, map_relay_error};
use super::connect::{Identity, session};
use crate::state::{Stores, ToastKind};
use gpui_kit::*;

/// `RelayEnvironmentAvailability`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Checking,
    Online,
    Offline,
    Error,
}

/// `RelayDiscoveredEnvironment`.
#[derive(Clone, Debug)]
pub struct Discovered {
    pub environment: RelayEnvironment,
    pub availability: Availability,
    pub status: Option<RelayStatus>,
    pub error: Option<String>,
}

/// `RelayEnvironmentDiscoveryState`.
#[derive(Clone, Debug, Default)]
pub struct Discovery {
    pub environments: Vec<Discovered>,
    /// Only a loaded account list tells a missing registration from an unknown one.
    pub listed: bool,
    pub refreshing: bool,
    pub error: Option<String>,
    generation: u64,
}

impl Discovery {
    pub fn get(&self, environment_id: &str) -> Option<&Discovered> {
        self.environments
            .iter()
            .find(|d| d.environment.environment_id == environment_id)
    }
}

#[derive(Default)]
pub struct CloudState {
    pub identity: Option<Identity>,
    /// Set while the browser sign-in is open; sending on it cancels the wait.
    pub signing_in: Option<async_channel::Sender<()>>,
    pub discovery: Discovery,
}

impl CloudState {
    pub fn signed_in(&self) -> bool {
        self.identity.is_some()
    }
}

/// `hasCloudPublicConfig`.
pub fn available() -> bool {
    super::connect::config().is_some()
}

impl Stores {
    /// Follows the T3 Connect sign-in: a sign-out or a refresh Clerk refuses for good removes
    /// the T3 Connect routes, as `cleanUpManagedRelayAccount` does.
    pub fn watch_connect(&self, cx: &mut App) {
        let connect = self.client.connect_state();
        let identity = connect.identity();
        let signed_in = identity.is_some();
        self.environments.update(cx, |store, _| store.cloud.identity = identity);
        if signed_in {
            self.refresh_relay_discovery(cx);
        }
        let stores = self.clone();
        let changes = connect.changes();
        cx.spawn(async move |cx| {
            while changes.recv().await.is_ok() {
                cx.update(|cx| stores.connect_changed(cx));
            }
        })
        .detach();
    }

    fn connect_changed(&self, cx: &mut App) {
        let identity = self.client.connect_state().identity();
        let previous = self.environments.read(cx).cloud.identity.clone();
        if previous == identity {
            return;
        }
        let switched = previous.is_some();
        self.environments.update(cx, |store, cx| {
            store.cloud.identity = identity.clone();
            store.cloud.discovery = Discovery {
                generation: store.cloud.discovery.generation + 1,
                ..Default::default()
            };
            store.account = Default::default();
            cx.notify();
        });
        if switched {
            self.remove_relay_routes(cx);
        }
        if identity.is_some() {
            self.refresh_relay_discovery(cx);
            // Cloud-account changes apply only to relay registrations.
            let relay: Vec<EnvId> = self
                .environments
                .read(cx)
                .catalog
                .environments
                .iter()
                .filter(|e| e.enabled && e.relay_managed())
                .map(|e| EnvId::new(&e.environment_id))
                .collect();
            for env in relay {
                self.client.retry(&env);
            }
        }
    }

    /// `removeRelayEnvironments`: every T3 Connect route goes, and an environment reached only
    /// through T3 Connect goes with it. Directly paired environments stay.
    fn remove_relay_routes(&self, cx: &mut App) {
        let relay: Vec<(EnvId, Vec<SavedRoute>)> = self
            .environments
            .read(cx)
            .catalog
            .environments
            .iter()
            .filter(|e| e.relay_managed())
            .map(|e| {
                (
                    EnvId::new(&e.environment_id),
                    super::routes::routes_after_removing(&e.routes, super::pairing::RELAY_ROUTE_ID),
                )
            })
            .collect();
        for (env, rest) in relay {
            if rest.is_empty() {
                self.remove_environment(&env, cx);
            } else {
                self.remove_route(&env, super::pairing::RELAY_ROUTE_ID, cx);
            }
        }
    }

    /// Opens the T3 Connect sign-in in the browser and waits for it to finish.
    pub fn sign_in_to_connect(&self, cx: &mut App) {
        if self.environments.read(cx).cloud.signing_in.is_some() {
            return;
        }
        let (cancel_tx, cancel_rx) = async_channel::bounded(1);
        let (url_tx, url_rx) = async_channel::bounded::<String>(1);
        self.environments.update(cx, |store, cx| {
            store.cloud.signing_in = Some(cancel_tx);
            cx.notify();
        });
        let connect = self.client.connect_state();
        let http = self.client.http_client();
        let result = self.client.spawn(async move {
            let result = session::sign_in(
                &connect,
                &http,
                move |url| {
                    let _ = url_tx.try_send(url);
                },
                cancel_rx,
            )
            .await;
            connect.notify();
            result
        });
        cx.spawn(async move |cx| {
            if let Ok(url) = url_rx.recv().await {
                cx.update(|cx| cx.open_url(&url));
            }
        })
        .detach();
        let stores = self.clone();
        cx.spawn(async move |cx| {
            let result = result.recv().await.unwrap_or_else(|_| Err(String::new()));
            cx.update(|cx| {
                stores.environments.update(cx, |store, cx| {
                    store.cloud.signing_in = None;
                    cx.notify();
                });
                match result {
                    Ok(_) => stores.connect_changed(cx),
                    // An empty message is a sign-in the user cancelled.
                    Err(message) if message.is_empty() => {}
                    Err(message) => {
                        stores.toast(ToastKind::Error, "Could not sign in to T3 Connect", Some(message.into()), Some(5), cx)
                    }
                }
            });
        })
        .detach();
    }

    pub fn cancel_connect_sign_in(&self, cx: &mut App) {
        let cancel = self.environments.update(cx, |store, cx| {
            cx.notify();
            store.cloud.signing_in.take()
        });
        if let Some(cancel) = cancel {
            let _ = cancel.try_send(());
        }
    }

    pub fn sign_out_of_connect(&self, cx: &mut App) {
        session::sign_out(&self.client.connect_state());
        self.connect_changed(cx);
    }

    /// `RelayEnvironmentDiscovery.refresh`: the account's environments, then each one's health.
    pub fn refresh_relay_discovery(&self, cx: &mut App) {
        let Some(config) = super::connect::config() else { return };
        let generation = self.environments.update(cx, |store, cx| {
            let discovery = &mut store.cloud.discovery;
            discovery.generation += 1;
            discovery.environments.clear();
            discovery.listed = false;
            discovery.refreshing = true;
            discovery.error = None;
            cx.notify();
            discovery.generation
        });
        let connect = self.client.connect_state();
        let http = self.client.http_client();
        let (items_tx, items_rx) = async_channel::unbounded::<DiscoveryUpdate>();
        self.client.spawn(async move {
            let (token, account) = match session::clerk_token(&connect, &http).await {
                Ok(token) => token,
                // Signed out settles to an empty list.
                Err(failure) if failure.reason == super::Reason::SignedOut => {
                    let _ = items_tx.send(DiscoveryUpdate::Done).await;
                    return;
                }
                Err(failure) => {
                    let _ = items_tx.send(DiscoveryUpdate::Failed(failure.detail)).await;
                    return;
                }
            };
            let relay = Relay {
                connect: &connect,
                http: &http,
                relay_url: &config.relay_url,
            };
            let environments = match relay.list_environments(&token).await {
                Ok(environments) => environments,
                Err(error) => {
                    let failure = map_relay_error(&error, "list relay-managed environments");
                    let _ = items_tx.send(DiscoveryUpdate::Failed(failure.detail)).await;
                    return;
                }
            };
            let _ = items_tx.send(DiscoveryUpdate::Listed(environments.clone())).await;
            let checks = environments.iter().map(|environment| {
                let (relay, token, account, items_tx) = (&relay, &token, &account, &items_tx);
                async move {
                    let status = relay.environment_status(token, account, environment).await;
                    let _ = items_tx
                        .send(DiscoveryUpdate::Status(
                            environment.environment_id.clone(),
                            status.map_err(|failure| failure.detail),
                        ))
                        .await;
                }
            });
            futures_util::future::join_all(checks).await;
            let _ = items_tx.send(DiscoveryUpdate::Done).await;
        });
        let store = self.environments.clone();
        cx.spawn(async move |cx| {
            while let Ok(update) = items_rx.recv().await {
                let done = matches!(update, DiscoveryUpdate::Done | DiscoveryUpdate::Failed(_));
                cx.update(|cx| {
                    store.update(cx, |store, cx| {
                        let discovery = &mut store.cloud.discovery;
                        if discovery.generation != generation {
                            return;
                        }
                        discovery.apply(update);
                        cx.notify();
                    })
                });
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Saves a listed environment with its T3 Connect route and connects it.
    pub fn connect_relay_environment(&self, environment: &RelayEnvironment, cx: &mut App) {
        let saved_without_relay = self
            .environments
            .read(cx)
            .catalog
            .get(&environment.environment_id)
            .is_some_and(|e| !e.relay_managed());
        let descriptor = self
            .environments
            .read(cx)
            .cloud
            .discovery
            .get(&environment.environment_id)
            .and_then(|d| d.status.as_ref())
            .and_then(|s| s.descriptor.clone());
        self.register_environment(
            SavedEnvironment {
                environment_id: environment.environment_id.clone(),
                label: environment.label.clone(),
                routes: vec![SavedRoute::Relay],
                enabled: true,
                descriptor,
            },
            cx,
        );
        let label = [("environment", environment.label.as_str())];
        let (title, description) = if saved_without_relay {
            (
                crate::i18n::t("T3 Connect route added"),
                crate::i18n::t_with(
                    "{environment} falls back to T3 Connect when its other routes are unreachable.",
                    &label,
                ),
            )
        } else {
            (
                crate::i18n::t("Environment added"),
                crate::i18n::t_with("Connecting to {environment} through T3 Connect.", &label),
            )
        };
        self.toast(ToastKind::Success, title, Some(description.into()), Some(5), cx);
    }
}

pub(crate) enum DiscoveryUpdate {
    Listed(Vec<RelayEnvironment>),
    Status(String, Result<RelayStatus, String>),
    Failed(String),
    Done,
}

impl Discovery {
    pub(crate) fn apply(&mut self, update: DiscoveryUpdate) {
        match update {
            DiscoveryUpdate::Listed(environments) => {
                self.listed = true;
                self.environments = environments
                    .into_iter()
                    .map(|environment| Discovered {
                        environment,
                        availability: Availability::Checking,
                        status: None,
                        error: None,
                    })
                    .collect();
            }
            DiscoveryUpdate::Status(environment_id, result) => {
                if let Some(entry) = self
                    .environments
                    .iter_mut()
                    .find(|d| d.environment.environment_id == environment_id)
                {
                    match result {
                        Ok(status) => {
                            entry.availability = if status.online {
                                Availability::Online
                            } else {
                                Availability::Offline
                            };
                            entry.status = Some(status);
                            entry.error = None;
                        }
                        Err(error) => {
                            entry.availability = Availability::Error;
                            entry.error = Some(error);
                        }
                    }
                }
            }
            DiscoveryUpdate::Failed(error) => {
                self.refreshing = false;
                self.error = Some(error);
            }
            DiscoveryUpdate::Done => self.refreshing = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Availability, Discovery, DiscoveryUpdate, RelayEnvironment};

    fn environment(id: &str) -> RelayEnvironment {
        RelayEnvironment {
            environment_id: id.into(),
            label: id.into(),
            http_base_url: format!("https://{id}.t3.codes/"),
            ws_base_url: format!("wss://{id}.t3.codes/"),
            provider_kind: "cloudflare".into(),
            linked_at: String::new(),
        }
    }

    #[test]
    fn discovery_lists_then_fills_each_status() {
        let mut discovery = Discovery {
            refreshing: true,
            ..Default::default()
        };
        discovery.apply(DiscoveryUpdate::Listed(vec![environment("a"), environment("b")]));
        assert!(discovery.listed);
        assert_eq!(discovery.get("a").unwrap().availability, Availability::Checking);
        discovery.apply(DiscoveryUpdate::Status("b".into(), Err("down".into())));
        assert_eq!(discovery.get("b").unwrap().availability, Availability::Error);
        discovery.apply(DiscoveryUpdate::Done);
        assert!(!discovery.refreshing);
        discovery.apply(DiscoveryUpdate::Failed("offline".into()));
        assert_eq!(discovery.error.as_deref(), Some("offline"));
    }
}
