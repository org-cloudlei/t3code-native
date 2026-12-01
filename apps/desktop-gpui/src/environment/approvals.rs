//! `ConnectDeviceApprovalCoordinator`: on every connected environment this session can manage
//! access on, it follows the access stream and asks about T3 Connect devices waiting for
//! approval, or, where approval is off, tells about devices that got in without it.

use super::EnvId;
use crate::i18n::{number, t, t_ctx, t_with};
use crate::model::toast::{Toast, ToastId};
use crate::state::{Route, Stores};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;

/// The access stream each watched environment's events arrive under.
pub const STREAM_KEY: &str = "connect-approvals:";

#[derive(Default)]
pub struct Approvals {
    watched: HashMap<EnvId, Watch>,
}

#[derive(Default)]
struct Watch {
    /// `AuthAccessSnapshot`'s pairing links and devices, folded from the stream.
    links: Vec<Value>,
    devices: Option<Vec<Value>>,
    /// The request toasts by pairing link id, with what they show.
    requests: HashMap<String, (ToastId, String)>,
    /// The new-device toast and the devices it names.
    announced: Option<(ToastId, String)>,
    subscribed: bool,
}

/// `describeConnectDeviceClient`: what a device says about itself. It can say anything, so the
/// code is what to trust.
pub fn describe_device(entry: &Value) -> String {
    let client = entry.get("client");
    let mut bits: Vec<String> = Vec::new();
    for key in ["label", "os", "browser", "ipAddress"] {
        if let Some(value) = client.and_then(|c| c.get(key)).and_then(Value::as_str)
            && !value.is_empty()
            && !bits.iter().any(|b| b == value)
        {
            bits.push(value.to_owned());
        }
    }
    if bits.is_empty() {
        t("Unknown device")
    } else {
        bits.join(" · ")
    }
}

/// `connectDeviceName`.
pub fn device_name(entry: &Value) -> String {
    let client = entry.get("client");
    ["label", "os", "browser"]
        .into_iter()
        .find_map(|key| client.and_then(|c| c.get(key)).and_then(Value::as_str))
        .map_or_else(|| t("this device"), str::to_owned)
}

fn millis(iso: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso?)
        .ok()
        .map(|at| at.timestamp_millis())
}

/// `unseenConnectDevices`: devices approved after `seen_through`, and the newest approval.
pub fn unseen_devices(devices: &[Value], seen_through: Option<i64>) -> (Vec<Value>, i64) {
    let newest = devices
        .iter()
        .filter_map(|d| millis(d.get("approvedAt").and_then(Value::as_str)))
        .max()
        .unwrap_or(0);
    match seen_through {
        // The first look marks what is there as seen.
        None => (Vec::new(), newest),
        Some(seen) => (
            devices
                .iter()
                .filter(|d| millis(d.get("approvedAt").and_then(Value::as_str)).is_some_and(|at| at > seen))
                .cloned()
                .collect(),
            seen.max(newest),
        ),
    }
}

/// Opens Settings → Sharing & access in this window.
pub fn open_access_settings(window: &mut Window, cx: &mut App) {
    let workspace = window
        .root::<gpui_kit::base::Root>()
        .flatten()
        .and_then(|root| root.read(cx).view().clone().downcast::<crate::ui::Workspace>().ok());
    match workspace {
        Some(workspace) => workspace.update(cx, |workspace, cx| {
            workspace.open_settings(crate::ui::settings::Pane::Access, window, cx)
        }),
        None => Stores::get(cx).navigate(Route::Settings, cx),
    }
}

impl Stores {
    /// Starts or ends each environment's watch as it connects and disconnects.
    pub(crate) fn sync_approvals(&self, cx: &mut App) {
        let connected: Vec<(EnvId, bool)> = self
            .environment_views(cx)
            .into_iter()
            .filter(|view| view.connected())
            .map(|view| {
                let config = self.config_for(&view.id, cx);
                let loaded = !config.read(cx).config.raw.is_null();
                (view.id, loaded)
            })
            .filter(|(_, loaded)| *loaded)
            .collect();
        let (start, stop) = self.environments.update(cx, |store, _| {
            let approvals = &mut store.approvals;
            let stop: Vec<EnvId> = approvals
                .watched
                .keys()
                .filter(|env| !connected.iter().any(|(c, _)| c == *env))
                .cloned()
                .collect();
            let start: Vec<EnvId> = connected
                .iter()
                .map(|(env, _)| env.clone())
                .filter(|env| !approvals.watched.contains_key(env))
                .collect();
            for env in &start {
                approvals.watched.insert(env.clone(), Watch::default());
            }
            let stopped: Vec<Watch> = stop
                .iter()
                .filter_map(|env| approvals.watched.remove(env))
                .collect();
            (start, stopped.into_iter().zip(stop).collect::<Vec<_>>())
        });
        for (watch, env) in stop {
            if watch.subscribed {
                self.client.on(&env).unsubscribe(format!("{STREAM_KEY}{env}"));
            }
            for (toast, _) in watch.requests.into_values().chain(watch.announced) {
                self.close_toast(toast, cx);
            }
        }
        for env in start {
            // Only a session that can approve is asked, as `useEnvironmentScope` gates it.
            let client = self.client.on(&env);
            let reply = client.http("GET", "/api/auth/session", None);
            let stores = self.clone();
            cx.spawn(async move |cx| {
                let session = reply.recv().await.ok().and_then(Result::ok);
                let can_write = session.as_ref().is_some_and(|session| {
                    ["permissions", "scopes"].iter().any(|key| {
                        session
                            .get(*key)
                            .and_then(Value::as_array)
                            .is_some_and(|scopes| scopes.iter().any(|s| s == "access:write"))
                    })
                });
                cx.update(|cx| {
                    let watching = stores.environments.update(cx, |store, _| {
                        match store.approvals.watched.get_mut(&env) {
                            Some(watch) if can_write => {
                                watch.subscribed = true;
                                true
                            }
                            _ => false,
                        }
                    });
                    if watching {
                        client.subscribe(format!("{STREAM_KEY}{env}"), "subscribeAuthAccess", json!({}));
                    }
                });
            })
            .detach();
        }
    }

    /// One access stream event for `env` (`applyAuthAccessStreamEvent`), then its toasts.
    pub(crate) fn apply_approvals(&self, env: &EnvId, item: &Value, cx: &mut App) {
        let found = self.environments.update(cx, |store, _| {
            let Some(watch) = store.approvals.watched.get_mut(env) else {
                return false;
            };
            let payload = item.get("payload").cloned().unwrap_or(Value::Null);
            match item.get("type").and_then(Value::as_str) {
                Some("snapshot") => {
                    watch.links = payload
                        .get("pairingLinks")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    // Older servers omit the list; they cannot hold devices for approval.
                    watch.devices = payload.get("connectDevices").and_then(Value::as_array).cloned();
                }
                Some("pairingLinkUpserted") => {
                    watch.links.retain(|link| link.get("id") != payload.get("id"));
                    watch.links.push(payload);
                }
                Some("pairingLinkRemoved") => {
                    watch.links.retain(|link| link.get("id") != payload.get("id"));
                }
                _ => {}
            }
            true
        });
        if found {
            self.show_approvals(env, cx);
        }
    }

    fn show_approvals(&self, env: &EnvId, cx: &mut App) {
        let Some(view) = self.environment_view(env, cx) else { return };
        let label = view.label.clone();
        let required = self
            .config_for(env, cx)
            .read(cx)
            .config
            .settings
            .get("requireConnectDeviceApproval")
            == Some(&json!(true));
        let now = chrono::Utc::now().timestamp_millis();
        let (links, devices) = {
            let store = self.environments.read(cx);
            let Some(watch) = store.approvals.watched.get(env) else { return };
            (watch.links.clone(), watch.devices.clone())
        };
        // The server publishes no event when a request expires, so each toast ends itself then.
        let live: Vec<(String, Value, i64)> = if required {
            links
                .iter()
                .filter_map(|link| {
                    let request = link.get("connectDeviceRequest")?.clone();
                    let remaining = millis(link.get("expiresAt").and_then(Value::as_str))? - now;
                    let id = link.get("id")?.as_str()?.to_owned();
                    (remaining > 0).then_some((id, request, remaining))
                })
                .collect()
        } else {
            Vec::new()
        };
        let stale: Vec<ToastId> = self.environments.update(cx, |store, _| {
            let Some(watch) = store.approvals.watched.get_mut(env) else {
                return Vec::new();
            };
            let ids: Vec<String> = watch
                .requests
                .keys()
                .filter(|id| !live.iter().any(|(live, _, _)| live == *id))
                .cloned()
                .collect();
            ids.iter().filter_map(|id| watch.requests.remove(id).map(|(toast, _)| toast)).collect()
        });
        for toast in stale {
            self.close_toast(toast, cx);
        }
        for (id, request, remaining) in live {
            let device = describe_device(&request);
            let code = request
                .get("verificationCode")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let rendered = format!("{code}:{device}");
            let tracked = self
                .environments
                .read(cx)
                .approvals
                .watched
                .get(env)
                .and_then(|w| w.requests.get(&id).cloned());
            if tracked.as_ref().is_some_and(|(_, shown)| *shown == rendered) {
                continue;
            }
            if let Some((toast, _)) = tracked {
                self.close_toast(toast, cx);
            }
            let answer = |path: &'static str, body: Value, failure: String| {
                let (stores, env, id) = (self.clone(), env.clone(), id.clone());
                move |toast: ToastId, _: &mut Window, cx: &mut App| {
                    stores.close_toast(toast, cx);
                    let reply = stores.client.on(&env).http("POST", path, Some(body.clone()));
                    let (stores, env, id, failure) = (stores.clone(), env.clone(), id.clone(), failure.clone());
                    cx.spawn(async move |cx| {
                        let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
                        if let Err(error) = result {
                            cx.update(|cx| {
                                stores.show_toast(Toast::error(failure).error_description(error), cx);
                                // A failed answer offers the request again.
                                stores.environments.update(cx, |store, _| {
                                    if let Some(watch) = store.approvals.watched.get_mut(&env) {
                                        watch.requests.remove(&id);
                                    }
                                });
                                stores.show_approvals(&env, cx);
                            });
                        }
                    })
                    .detach();
                }
            };
            let toast = Toast::info(t_with(
                "A device wants to connect to {environmentLabel}",
                &[("environmentLabel", &label)],
            ))
            .description(t_with(
                "{device}. Approve only if it shows code {code}.",
                &[("device", &device), ("code", &code)],
            ))
                .timeout(std::time::Duration::from_millis(remaining as u64))
                .hide_copy()
                .stacked()
                .secondary_action(t_ctx("Review", "verb, opens the device in settings"), |_, window, cx| {
                    open_access_settings(window, cx)
                })
                .secondary_action(
                    t("Deny"),
                    answer("/api/auth/pairing-links/revoke", json!({ "id": id }), t("Could not deny the device")),
                )
                .action(
                    t("Approve"),
                    answer(
                        "/api/auth/connect-devices/approve",
                        json!({ "pairingLinkId": id }),
                        t("Could not approve the device"),
                    ),
                );
            let toast = self.show_toast(toast, cx);
            self.environments.update(cx, |store, _| {
                if let Some(watch) = store.approvals.watched.get_mut(env) {
                    watch.requests.insert(id, (toast, rendered));
                }
            });
        }
        self.announce_devices(env, &label, required, devices, cx);
    }

    /// `NewConnectDeviceToast`: devices approved by hand are already known, so only a host that
    /// skips approval announces them.
    fn announce_devices(&self, env: &EnvId, label: &str, required: bool, devices: Option<Vec<Value>>, cx: &mut App) {
        let Some(devices) = devices else { return };
        let connect = self.client.connect_state();
        let seen_through = connect.read(|d| d.seen_devices.get(env.as_str()).copied());
        let (unseen, newest) = unseen_devices(&devices, seen_through);
        let mark_seen = {
            let (connect, env) = (connect.clone(), env.as_str().to_owned());
            move || {
                connect.update(|d| {
                    let seen = d.seen_devices.entry(env.clone()).or_insert(0);
                    *seen = (*seen).max(newest);
                })
            }
        };
        let shown = self
            .environments
            .read(cx)
            .approvals
            .watched
            .get(env)
            .and_then(|w| w.announced.clone());
        if required || unseen.is_empty() {
            if let Some((toast, _)) = shown {
                self.close_toast(toast, cx);
                self.environments.update(cx, |store, _| {
                    if let Some(watch) = store.approvals.watched.get_mut(env) {
                        watch.announced = None;
                    }
                });
            }
            if seen_through != Some(newest) {
                mark_seen();
            }
            return;
        }
        let rendered = unseen
            .iter()
            .filter_map(|d| d.get("proofKeyThumbprint").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(",");
        if shown.as_ref().is_some_and(|(_, key)| *key == rendered) {
            return;
        }
        if let Some((toast, _)) = shown {
            self.close_toast(toast, cx);
        }
        let description = if unseen.len() == 1 {
            t_with(
                "{device} connected through {product}. Not you? Review it.",
                &[("device", &describe_device(&unseen[0])), ("product", "T3 Connect")],
            )
        } else {
            t_with(
                "{count, plural, one {{count} device} other {{count} devices}} connected through {product}. Not you? Review them.",
                &[("count", &number(unseen.len())), ("product", "T3 Connect")],
            )
        };
        let stores = self.clone();
        let toast = Toast::warning(t_with(
            "New device signed in to {environmentLabel}",
            &[("environmentLabel", label)],
        ))
            .description(description)
            .sticky()
            .hide_copy()
            .stacked()
            .action(t_ctx("Review", "verb, opens the device in settings"), move |toast, window, cx| {
                mark_seen();
                stores.close_toast(toast, cx);
                open_access_settings(window, cx);
            });
        let toast = self.show_toast(toast, cx);
        self.environments.update(cx, |store, _| {
            if let Some(watch) = store.approvals.watched.get_mut(env) {
                watch.announced = Some((toast, rendered));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{describe_device, device_name, unseen_devices};
    use serde_json::json;

    #[test]
    fn devices_describe_themselves_without_repeats() {
        let device = json!({"client": {"label": "Pixel", "os": "Android", "browser": "Android", "ipAddress": "10.0.0.2"}});
        assert_eq!(describe_device(&device), "Pixel · Android · 10.0.0.2");
        assert_eq!(describe_device(&json!({})), "Unknown device");
        assert_eq!(device_name(&json!({"client": {"os": "macOS"}})), "macOS");
        assert_eq!(device_name(&json!({})), "this device");
    }

    #[test]
    fn only_devices_approved_since_the_last_look_are_new() {
        let devices = vec![
            json!({"proofKeyThumbprint": "a", "approvedAt": "2026-11-01T10:00:00.000Z"}),
            json!({"proofKeyThumbprint": "b", "approvedAt": "2026-11-02T10:00:00.000Z"}),
        ];
        let (unseen, newest) = unseen_devices(&devices, None);
        assert!(unseen.is_empty(), "the first look marks what is there as seen");
        let (unseen, _) = unseen_devices(&devices, Some(newest - 1));
        assert_eq!(unseen.len(), 1);
        assert_eq!(unseen[0]["proofKeyThumbprint"], "b");
        assert!(unseen_devices(&devices, Some(newest)).0.is_empty());
    }

    #[test]
    fn the_first_device_on_a_host_that_had_none_is_new() {
        let (_, newest) = unseen_devices(&[], None);
        let stranger = json!({"proofKeyThumbprint": "s", "approvedAt": "2026-11-02T10:00:00.000Z"});
        assert_eq!(unseen_devices(std::slice::from_ref(&stranger), Some(newest)).0.len(), 1);
    }
}
