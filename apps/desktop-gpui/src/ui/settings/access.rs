//! Sharing & access (`ConnectionsSettings.tsx` with `view="access"`, `AuthorizedClientsSettings.tsx`,
//! `SessionPermissions.tsx`, `EnvironmentIconPicker.tsx`, `LocalEnvironmentMcpUrlRow`, and the MCP
//! wizard's gate in `mcp/UseInAnotherAppDialog.tsx`): this machine's server, who may reach it, and
//! the pairing links and client sessions it issued. Pairing and revoking use the environment's
//! `/api/auth` routes; the lists follow `subscribeAuthAccess`.

use crate::i18n::intl::{self, TimestampFormat};
use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::kit;
use super::panes::{self, Folded, PaneDialog, machine_icon, pretty, sm_outline, xs_button};
use super::{SettingsView, patch};
use crate::model::toast::Toast;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

mod cloud_link;
mod connect_devices;

pub(super) const STREAM_KEY: &str = "settings:auth-access";
pub(super) const STREAM_TAG: &str = "subscribeAuthAccess";

/// `AUTH_SCOPE_OPTIONS` (`packages/shared/src/authScopeOptions.ts`).
const SCOPES: &[(&str, &str, &str)] = &[
    (
        "orchestration:read",
        "View environment",
        "Read threads, status, checkpoints, and configuration.",
    ),
    (
        "orchestration:operate",
        "Operate tasks",
        "Start, update, and stop tasks.",
    ),
    (
        "settings:write",
        "Change environment settings",
        "Edit environment preferences and keybindings.",
    ),
    (
        "providers:manage",
        "Manage providers",
        "Configure, install, sign in to, and update providers and usage sources.",
    ),
    (
        "environment:maintain",
        "Maintain environment",
        "Update the server and control environment processes.",
    ),
    (
        "preview:operate",
        "Control previews",
        "Open browser previews and host browser automation.",
    ),
    (
        "diagnostics:read",
        "View diagnostics and usage",
        "Read process diagnostics, resource history, and usage totals.",
    ),
    (
        "terminal:read",
        "View terminals",
        "Read existing terminal output and status.",
    ),
    (
        "terminal:operate",
        "Use terminals",
        "Create terminals and send input to running shells.",
    ),
    (
        "source-control:write",
        "Change source control",
        "Commit, push, manage branches and repositories, and change pull requests.",
    ),
    (
        "filesystem:read",
        "Read files",
        "Browse host files, search workspaces, and inspect local changes.",
    ),
    (
        "filesystem:write",
        "Write files",
        "Edit workspace files and save plans to disk.",
    ),
    (
        "access:read",
        "View access",
        "Inspect pairing links and authorized clients.",
    ),
    (
        "access:write",
        "Manage access",
        "Issue and revoke credentials for other clients.",
    ),
    (
        "relay:read",
        "View relay",
        "Inspect managed relay connectivity.",
    ),
    (
        "relay:write",
        "Manage relay",
        "Update relay preferences or unlink T3 Connect.",
    ),
    (
        "relay:configure",
        "Configure relay (admin)",
        "Set up or replace T3 Connect, including its trusted pairing credential issuer.",
    ),
];

/// `AuthStandardClientScopes`: everything but `relay:configure`.
fn standard_scopes() -> Vec<&'static str> {
    SCOPES
        .iter()
        .map(|(scope, ..)| *scope)
        .filter(|scope| *scope != "relay:configure")
        .collect()
}

const READ_ONLY_SCOPES: &[&str] = &[
    "orchestration:read",
    "filesystem:read",
    "diagnostics:read",
    "terminal:read",
];

/// `legacyParents` in `packages/contracts/src/auth.ts`: what an older session's scope implies.
fn legacy_parent(scope: &str) -> Option<&'static str> {
    Some(match scope {
        "filesystem:read" | "diagnostics:read" => "orchestration:read",
        "settings:write"
        | "providers:manage"
        | "environment:maintain"
        | "preview:operate"
        | "source-control:write"
        | "filesystem:write" => "orchestration:operate",
        "terminal:read" => "terminal:operate",
        _ => return None,
    })
}

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    value?.as_array().map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect()
    })
}

/// `sessionGrantsScope`.
pub(super) fn grants(session: &Value, scope: &str) -> bool {
    if session.get("authenticated") != Some(&json!(true)) {
        return false;
    }
    if let Some(permissions) = strings(session.get("permissions")) {
        return permissions.iter().any(|p| p == scope);
    }
    let scopes = strings(session.get("scopes")).unwrap_or_default();
    if scopes.iter().any(|s| s == scope) {
        return true;
    }
    if session.pointer("/auth/serverUpdateScope").is_some() {
        return false;
    }
    legacy_parent(scope).is_some_and(|parent| scopes.iter().any(|s| s == parent))
}

/// `togglePairingScopeSelection`: `terminal:operate` keeps `terminal:read` with it.
fn toggle_scope(current: &[&'static str], scope: &'static str, checked: bool) -> Vec<&'static str> {
    let without: Vec<&'static str> = current.iter().copied().filter(|s| *s != scope).collect();
    if !checked {
        return if scope == "terminal:read" {
            without
                .into_iter()
                .filter(|s| *s != "terminal:operate")
                .collect()
        } else {
            without
        };
    }
    let mut next = without;
    next.push(scope);
    if scope == "terminal:operate" && !next.contains(&"terminal:read") {
        next.push("terminal:read");
    }
    next
}

/// `{n}s`, `{n}m` … as `timestampFormat.ts` abbreviates them.
fn expires_in(iso: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let total = (at.with_timezone(&chrono::Utc) - now).num_milliseconds();
    if total <= 0 {
        return t("Expired");
    }
    let total = total / 1000;
    if total < 5 {
        return t("Expires in a moment");
    }
    let (days, hours, minutes, seconds) = (
        total / 86_400,
        total % 86_400 / 3600,
        total % 3600 / 60,
        total % 60,
    );
    let mut parts = Vec::new();
    let largest = if days > 0 {
        3
    } else if hours > 0 {
        2
    } else if minutes > 0 {
        1
    } else {
        0
    };
    for (unit, value, suffix) in [
        (3, days, 'd'),
        (2, hours, 'h'),
        (1, minutes, 'm'),
        (0, seconds, 's'),
    ] {
        if unit <= largest && (unit == largest || value > 0) {
            parts.push(kit::unit_label(value, suffix));
        }
    }
    t_with("Expires in {duration}", &[("duration", &parts.join(" "))])
}

/// `formatElapsedDurationLabel`.
fn elapsed(iso: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let seconds = (now - at.with_timezone(&chrono::Utc)).num_seconds();
    match seconds {
        ..5 => t("just now"),
        5..60 => kit::unit_label(seconds, 's'),
        60..3600 => kit::unit_label(seconds / 60, 'm'),
        3600..86_400 => kit::unit_label(seconds / 3600, 'h'),
        _ => kit::unit_label(seconds / 86_400, 'd'),
    }
}

/// `formatAccessTimestamp`: `formatDateTimeTimestamp` on the viewer's clock, else the value.
fn timestamp(iso: &str, format: TimestampFormat) -> String {
    intl::local(iso).map_or_else(|| iso.to_owned(), |at| intl::date_time_timestamp(at, format))
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// A record's scopes: `permissions` when the server sends them, else the legacy `scopes`.
fn record_scopes(record: &Value) -> Vec<String> {
    strings(record.get("permissions"))
        .or_else(|| strings(record.get("scopes")))
        .unwrap_or_default()
}

#[derive(Default)]
pub(super) struct AccessState {
    /// `AuthAccessSnapshot`, folded from `subscribeAuthAccess` (`applyAuthAccessStreamEvent`).
    pub snapshot: Option<Value>,
    /// `/api/auth/session`: this client's own session and what it may do.
    pub session: Option<Result<Value, String>>,
    /// Credentials of the links this client created, which listings never return.
    pub credentials: HashMap<String, String>,
    pub newest: Option<String>,
    pub revoking_link: Option<String>,
    pub revoking_client: Option<String>,
    pub revoking_others: bool,
    pub error: Option<String>,
    pub clients_open: bool,
    pub permissions_open: bool,
    pub icon_menu: bool,
    /// The T3 Connect device or request being approved, denied or revoked.
    pub connect_busy: Option<String>,
    /// Re-renders every second while a link counts down (`useNowSecond`).
    tick: Option<Task<()>>,
    /// T3 Connect for this machine.
    pub cloud: cloud_link::CloudLink,
    /// The environment picked in "Showing access for".
    pub environment: Option<crate::environment::EnvId>,
}

impl AccessState {
    /// A fresh page for `environment`.
    pub(super) fn for_environment(environment: crate::environment::EnvId) -> Self {
        Self {
            environment: Some(environment),
            ..Default::default()
        }
    }

    pub fn fold(&mut self, event: &Value) {
        let payload = event.get("payload").cloned().unwrap_or(Value::Null);
        let upsert = |snapshot: &mut Value, list: &str, key: &str| {
            let id = payload.get(key).cloned();
            if let Some(items) = snapshot.get_mut(list).and_then(Value::as_array_mut) {
                items.retain(|item| item.get(key) != id.as_ref());
                items.push(payload.clone());
            }
        };
        let remove = |snapshot: &mut Value, list: &str, key: &str| {
            let id = payload.get(key).cloned();
            if let Some(items) = snapshot.get_mut(list).and_then(Value::as_array_mut) {
                items.retain(|item| item.get(key) != id.as_ref());
            }
        };
        match str_of(event, "type") {
            Some("snapshot") => self.snapshot = Some(payload.clone()),
            Some(kind) => {
                let snapshot = self
                    .snapshot
                    .get_or_insert_with(|| json!({"pairingLinks": [], "clientSessions": []}));
                match kind {
                    "pairingLinkUpserted" => upsert(snapshot, "pairingLinks", "id"),
                    "pairingLinkRemoved" => remove(snapshot, "pairingLinks", "id"),
                    "clientUpserted" => upsert(snapshot, "clientSessions", "sessionId"),
                    "clientRemoved" => remove(snapshot, "clientSessions", "sessionId"),
                    _ => {}
                }
            }
            None => {}
        }
    }

    fn session(&self) -> Option<&Value> {
        match &self.session {
            Some(Ok(session)) => Some(session),
            _ => None,
        }
    }

    pub(super) fn can(&self, scope: &str) -> bool {
        self.session().is_some_and(|session| grants(session, scope))
    }

    /// The scopes this session may hand on (`permissions ?? scopes`).
    fn delegatable(&self) -> Vec<String> {
        self.session()
            .filter(|session| session.get("authenticated") == Some(&json!(true)))
            .and_then(|session| {
                strings(session.get("permissions")).or_else(|| strings(session.get("scopes")))
            })
            .unwrap_or_default()
    }

    /// `sortDesktopPairingLinks`, without T3 Connect devices waiting for approval.
    fn pairing_links(&self) -> Vec<Value> {
        let now = chrono::Utc::now();
        let mut links: Vec<Value> = self
            .snapshot
            .as_ref()
            .and_then(|s| s.get("pairingLinks"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|link| link.get("connectDeviceRequest").is_none())
            .filter(|link| {
                str_of(link, "expiresAt")
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .is_none_or(|at| at > now)
            })
            .collect();
        links.sort_by(|a, b| str_of(b, "createdAt").cmp(&str_of(a, "createdAt")));
        links
    }

    /// `sortDesktopClientSessions`: this one, then connected ones, then the newest.
    fn client_sessions(&self) -> Vec<Value> {
        let mut sessions: Vec<Value> = self
            .snapshot
            .as_ref()
            .and_then(|s| s.get("clientSessions"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let flag = |s: &Value, key: &str| s.get(key) == Some(&json!(true));
        sessions.sort_by(|a, b| {
            flag(b, "current")
                .cmp(&flag(a, "current"))
                .then(flag(b, "connected").cmp(&flag(a, "connected")))
                .then(str_of(b, "issuedAt").cmp(&str_of(a, "issuedAt")))
        });
        sessions
    }
}

/// `summarizeAuthorizedClients`.
fn summary(sessions: usize, links: usize) -> String {
    let clients = t_with(
        "{count, plural, one {{count} client} other {{count} clients}}",
        &[("count", &crate::i18n::number(sessions))],
    );
    if links == 0 {
        return clients;
    }
    let links = t_with(
        "{count, plural, one {{count} pairing link} other {{count} pairing links}}",
        &[("count", &crate::i18n::number(links))],
    );
    format!("{clients} · {links}")
}

impl SettingsView {
    pub(super) fn load_session(&mut self, cx: &mut Context<Self>) {
        let reply = self.stores.client.http("GET", "/api/auth/session", None);
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.panes.access.session = Some(result);
                if this.pane == super::Pane::Access {
                    this.load_cloud_link(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// An `/api/auth` POST whose failure becomes a toast titled `failure`.
    fn access_request(
        &mut self,
        path: &'static str,
        body: Option<Value>,
        failure: String,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value, String>, &mut Context<Self>) + 'static,
    ) {
        self.panes.access.error = None;
        let reply = self.stores.client.http("POST", path, body);
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = &result {
                    this.panes.access.error = Some(error.clone());
                    this.stores
                        .show_toast(Toast::error(failure).error_description(error.clone()), cx);
                }
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn revoke_link(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.panes.access.can("access:write") {
            return;
        }
        self.panes.access.revoking_link = Some(id.clone());
        self.access_request(
            "/api/auth/pairing-links/revoke",
            Some(json!({ "id": id })),
            t("Could not revoke pairing link"),
            cx,
            |this, _, _| this.panes.access.revoking_link = None,
        );
    }

    fn revoke_client(&mut self, session_id: String, cx: &mut Context<Self>) {
        if !self.panes.access.can("access:write") {
            return;
        }
        self.panes.access.revoking_client = Some(session_id.clone());
        self.access_request(
            "/api/auth/clients/revoke",
            Some(json!({ "sessionId": session_id })),
            t("Could not revoke client access"),
            cx,
            |this, _, _| this.panes.access.revoking_client = None,
        );
    }

    fn revoke_others(&mut self, cx: &mut Context<Self>) {
        if !self.panes.access.can("access:write") {
            return;
        }
        self.panes.access.revoking_others = true;
        self.access_request(
            "/api/auth/clients/revoke-others",
            None,
            t("Could not revoke other clients"),
            cx,
            |this, result, cx| {
                this.panes.access.revoking_others = false;
                if let Ok(result) = result {
                    let count = result.get("revokedCount").and_then(Value::as_u64).unwrap_or(0);
                    let title = if count == 1 {
                        t("Revoked 1 other client")
                    } else {
                        t_with(
                            "{count, plural, other {Revoked {count} clients}}",
                            &[("count", &crate::i18n::number(count))],
                        )
                    };
                    this.stores.show_toast(
                        Toast::success(title).description(t(
                            "Other paired clients will need a new pairing link before reconnecting.",
                        )),
                        cx,
                    );
                }
            },
        );
    }

    fn open_create_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let delegatable = self.panes.access.delegatable();
        let scopes = standard_scopes()
            .into_iter()
            .filter(|scope| delegatable.iter().any(|d| d == scope))
            .collect();
        self.panes.dialog = Some(PaneDialog::CreateLink {
            scopes,
            creating: false,
        });
        let input = self.panes.pairing_label.clone();
        input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn create_pairing_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let delegatable = self.panes.access.delegatable();
        let Some(PaneDialog::CreateLink { scopes, creating }) = &mut self.panes.dialog else {
            return;
        };
        let selected: Vec<&str> = scopes
            .iter()
            .copied()
            .filter(|scope| delegatable.iter().any(|d| d == scope))
            .collect();
        if *creating || selected.is_empty() || !self.panes.access.can("access:write") {
            return;
        }
        *creating = true;
        let label = self.panes.pairing_label.read(cx).value().trim().to_owned();
        let mut body = json!({ "scopes": selected });
        if !label.is_empty() {
            body["label"] = json!(label);
        }
        let reply = self
            .stores
            .client
            .http("POST", "/api/auth/pairing-token", Some(body));
        cx.spawn_in(window, async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(created) => {
                        if let (Some(id), Some(credential)) =
                            (str_of(&created, "id"), str_of(&created, "credential"))
                        {
                            this.panes
                                .access
                                .credentials
                                .insert(id.into(), credential.into());
                            this.panes.access.newest = Some(id.into());
                            // `defaultShareOpen`: the link just made opens to its share panel.
                            this.panes.network.share_open.insert(id.into());
                        }
                        if matches!(this.panes.dialog, Some(PaneDialog::CreateLink { .. })) {
                            this.close_pane_dialog(window, cx);
                        }
                    }
                    Err(error) => {
                        if let Some(PaneDialog::CreateLink { creating, .. }) =
                            &mut this.panes.dialog
                        {
                            *creating = false;
                        }
                        this.stores.show_toast(
                            Toast::error(t("Could not create pairing URL")).error_description(error),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Keeps "Expires in …" current while a link is listed, then stops.
    fn ensure_tick(&mut self, counting: bool, cx: &mut Context<Self>) {
        if !counting {
            self.panes.access.tick = None;
            return;
        }
        if self.panes.access.tick.is_some() {
            return;
        }
        self.panes.access.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let showing = this
                    .update(cx, |this, cx| {
                        let showing = this.open && this.pane == super::Pane::Access;
                        if showing {
                            cx.notify();
                        } else {
                            this.panes.access.tick = None;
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

    pub(super) fn render_access(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let (raw, settings, label) = {
            let config = &self.stores.config.read(cx).config;
            (
                config.raw.clone(),
                config.settings.clone(),
                config.environment_label(),
            )
        };
        let loaded = !raw.is_null();
        let settings = &settings;
        let detected = raw
            .pointer("/environment/platform/machine")
            .and_then(Value::as_str);
        let kind = settings
            .get("environmentIcon")
            .and_then(Value::as_str)
            .or(detected)
            .unwrap_or("server")
            .to_owned();
        let base = crate::backend::http_base();
        let version = raw
            .pointer("/environment/serverVersion")
            .and_then(Value::as_str);
        let version_text = [
            version.map(str::to_owned),
            base.as_ref().map(|b| format!("{b}/")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        // This app's own server: its version, network and MCP URL are this machine's.
        let primary = self.access_environment(cx).is_none_or(|env| env.is_primary());
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.extend(primary.then(|| {
            kit::row("access-version", t("Version"))
                .desc(pretty(if version_text.is_empty() {
                    t("Loading…")
                } else {
                    version_text
                }))
                .when_some(loaded.then_some(()), |row, _| {
                    row.control(
                        div()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(t("Up to date")),
                    )
                })
                .into_any_element()
        }));
        if primary && self.manages_local_backend() {
            rows.extend(self.render_network_rows(cx));
        }
        rows.extend(self.render_cloud_link(cx));
        // `LocalEnvironmentMcpUrlRow`: the tunnel's address when T3 Connect has one.
        let link_state = self.panes.access.cloud.state.as_ref().and_then(|s| s.as_ref().ok());
        let tunnel_url = link_state
            .and_then(|s| s.get("tunnelHostname"))
            .and_then(Value::as_str)
            .filter(|host| {
                let labels: Vec<&str> = host.split('.').collect();
                labels.len() > 1 && labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            })
            .map(|host| format!("https://{}/mcp", host.to_lowercase()));
        let tunnel_reachability = tunnel_url
            .as_ref()
            .and_then(|_| link_state?.pointer("/reachability/status").and_then(Value::as_str));
        if let Some(url) = tunnel_url.clone().or_else(|| base.as_ref().map(|base| format!("{base}/mcp"))).filter(|_| primary) {
            let loopback = crate::environment::pr_routing::is_loopback(Some(&url));
            let description = match tunnel_reachability {
                Some("reachable") => t_with("Tunnel connected. Give this URL to a hosted agent, such as ChatGPT: {url}", &[("url", &url)]),
                Some("unreachable") => t_with(
                    "T3 Connect is unreachable right now, so a hosted agent can use this URL after the tunnel recovers: {url}",
                    &[("url", &url)],
                ),
                _ if tunnel_url.is_some() => t_with("Give this URL to a hosted agent, such as ChatGPT: {url}", &[("url", &url)]),
                _ if loopback => t_with("Give this URL to an agent running on this machine: {url}", &[("url", &url)]),
                _ => t_with("Give this URL to an agent that can reach this environment: {url}", &[("url", &url)]),
            };
            let stores = self.stores.clone();
            let copied = url.clone();
            rows.push(
                kit::row("access-mcp-url", t("MCP URL"))
                    .desc(pretty(description))
                    .control(
                        sm_outline("access-mcp-copy", t("Copy"), true, cx).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                                stores.show_toast(
                                    Toast::success(t("MCP URL copied")).description(t_with(
                                        "Add it to an agent, e.g. claude mcp add --transport http t3 {url}",
                                        &[("url", &copied)],
                                    )),
                                    cx,
                                );
                            },
                        ),
                    )
                    .into_any_element(),
            );
        }
        if raw.pointer("/environment/capabilities/previewTunnelSetting") == Some(&json!(true)) {
            let on = settings.get("enablePreviewTunnel") != Some(&json!(false))
                && raw.pointer("/managedPolicy/limits/previewTunnel") != Some(&json!(false));
            let stores = self.stores.clone();
            rows.push(
                kit::row("access-preview-tunnel", t("Preview tunnel"))
                    .desc(pretty(t("Lets other devices open this machine's local servers: browser tabs loaded on the device, Open on this device, and port forwarding. Off: browser tabs stream from this machine.")))
                    .control(kit::switch(
                        "access-preview-tunnel",
                        on,
                        self.panes.access.can("access:write"),
                        move |enabled, _, _| patch(&stores, json!({"enablePreviewTunnel": enabled})),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        if loaded {
            rows.push(self.render_permissions(cx));
        }
        let machine = kit::section(label.clone())
            .icon(machine_icon(&kind).size(px(16.)).flex_none())
            .header_action(self.render_machine_menu(&kind, detected, cx))
            .children(rows)
            .into_any_element();
        let mut sections: Vec<AnyElement> = self.access_picker(cx).into_iter().collect();
        sections.push(machine);
        let access = &self.panes.access;
        let (can_read, can_write) = (access.can("access:read"), access.can("access:write"));
        let links = access.pairing_links();
        let sessions = access.client_sessions();
        let counting = can_read
            && links.iter().any(|link| {
                str_of(link, "id")
                    .is_some_and(|id| access.clients_open || access.newest.as_deref() == Some(id))
            });
        if can_read || can_write {
            let newest = access
                .newest
                .as_ref()
                .and_then(|id| {
                    links
                        .iter()
                        .find(|link| str_of(link, "id") == Some(id.as_str()))
                })
                .cloned();
            let collapsed = (can_read).then_some(newest).flatten().map(|link| {
                div()
                    .child(self.render_pairing_link(&link, cx))
                    .into_any_element()
            });
            let mut list: Vec<AnyElement> = Vec::new();
            if can_read {
                if let Some(error) = &self.panes.access.error {
                    list.push(
                        div()
                            .px_4()
                            .py_3()
                            .tw_xs()
                            .text_color(theme.danger)
                            .child(error.clone())
                            .into_any_element(),
                    );
                }
                for link in &links {
                    list.push(self.render_pairing_link(link, cx));
                }
                for session in &sessions {
                    list.push(self.render_client_session(session, cx));
                }
                if links.is_empty() && sessions.is_empty() && self.panes.access.snapshot.is_some() {
                    list.push(
                        div()
                            .px_4()
                            .py_3()
                            .tw_xs()
                            .text_color(theme.muted_foreground.opacity(0.6))
                            .child(jsx("No pairing links or client sessions."))
                            .into_any_element(),
                    );
                }
            } else {
                list.push(
                    div()
                        .px_4()
                        .py_3()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(jsx("This connection can create access links but cannot view authorized clients."))
                        .into_any_element(),
                );
            }
            let others = sessions
                .iter()
                .any(|session| session.get("current") != Some(&json!(true)));
            let control = can_write.then(|| self.render_clients_actions(others, cx));
            let view = cx.entity().downgrade();
            sections.push(panes::folded(
                Folded {
                    id: "authorized-clients",
                    open: self.panes.access.clients_open,
                    title: "Authorized clients",
                    summary: Some(summary(sessions.len(), links.len())),
                    control,
                    collapsed,
                    rows: vec![
                        div()
                            .id("authorized-clients-list")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .children(list.into_iter().enumerate().map(|(index, row)| {
                                div()
                                    .when(index > 0, |d| {
                                        d.border_t_1().border_color(theme.border.opacity(0.5))
                                    })
                                    .child(row)
                            }))
                            .into_any_element(),
                    ],
                },
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.panes.access.clients_open ^= true;
                        cx.notify();
                    });
                },
                cx,
            ));
        }
        sections.extend(self.render_connect_devices(cx));
        self.ensure_tick(counting, cx);
        sections
    }

    /// The Permissions fold (`SessionPermissions`) at the end of the machine's card.
    fn render_permissions(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.panes.access.permissions_open;
        let connected =
            self.stores.shell.read(cx).connection == crate::state::Connection::Connected;
        let body = match (&self.panes.access.session, connected) {
            (Some(Ok(session)), true) if session.get("authenticated") == Some(&json!(true)) => {
                let cell = |scope: &str, title: &'static str| {
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .justify_between()
                        .gap_3()
                        .child(div().text_color(theme.foreground).child(t(title)))
                        .child(div().flex_none().text_color(theme.muted_foreground).child(
                            if grants(session, scope) {
                                t_ctx("Allowed", "permission state")
                            } else {
                                t("Not granted")
                            },
                        ))
                };
                v_flex()
                    .py_3()
                    .gap_3()
                    .tw_xs()
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(jsx("These permissions apply to this client’s current connection.")),
                    )
                    .child(v_flex().gap_2().children(SCOPES.chunks(2).map(|pair| {
                        h_flex()
                            .gap_6()
                            .items_start()
                            .children(pair.iter().map(|(scope, title, _)| cell(scope, title)))
                            .when(pair.len() == 1, |row| row.child(div().flex_1()))
                    })))
                    .into_any_element()
            }
            (session, connected) => div()
                .py_3()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(t(if !connected {
                    "Connect to this environment to view this session’s permissions."
                } else {
                    match session {
                        Some(Ok(_)) => {
                            "This environment did not accept your session. Reconnect to try again."
                        }
                        Some(Err(_)) => {
                            "Could not verify your permissions. Retrying automatically."
                        }
                        None => "Checking permissions…",
                    }
                }))
                .into_any_element(),
        };
        let muted = theme.muted_foreground;
        v_flex()
            .px_4()
            .child(
                h_flex()
                    .id("access-permissions")
                    .min_h(px(44.))
                    .gap_2()
                    .cursor_pointer()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(t("Permissions"))
                    .child(
                        lucide(if open {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size(px(12.))
                        .text_color(muted),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.panes.access.permissions_open ^= true;
                        cx.notify();
                    })),
            )
            .when(open, |d| d.child(body))
            .into_any_element()
    }

    /// The machine's `…` menu: its Icon submenu (`EnvironmentIconMenu`).
    fn render_machine_menu(
        &self,
        kind: &str,
        detected: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let reset = view.clone();
        let kind = kind.to_owned();
        let detected_kind = detected.unwrap_or("server").to_owned();
        let has_detected = detected.is_some();
        let locked = (!self.panes.access.can("settings:write"))
            .then_some("Your session on this environment cannot change its settings.");
        let trigger = kit::ghost_icon_button("access-machine-menu", Lucide::Ellipsis, 24., 14., cx);
        Popover::new("access-machine-menu-popover")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .on_open_change(move |open, _, cx| {
                if !*open {
                    let _ = reset.update(cx, |this, _| this.panes.access.icon_menu = false);
                }
            })
            .trigger(popup::trigger(trigger).tooltip(t("More actions for this machine")))
            .content(move |_, _, cx| {
                let theme = cx.theme().clone();
                let open = view
                    .upgrade()
                    .is_some_and(|view| view.read(cx).panes.access.icon_menu);
                let stores = crate::state::Stores::get(cx);
                let toggle = view.clone();
                let sub_trigger = popup::item("access-icon-menu", cx)
                    .when(open, |d| d.bg(theme.accent))
                    .child(
                        machine_icon(&kind)
                            .size(px(16.))
                            .mx(px(-2.))
                            .text_color(theme.muted_foreground.opacity(0.8)),
                    )
                    .child(jsx("Icon"))
                    .child(
                        lucide(Lucide::ChevronRight)
                            .size(px(16.))
                            .ml_auto()
                            .mr(px(-2.))
                            .text_color(theme.muted_foreground.opacity(0.8)),
                    )
                    .on_hover({
                        let toggle = toggle.clone();
                        move |hovered, _, cx| {
                            if *hovered {
                                let _ = toggle.update(cx, |this, cx| {
                                    this.panes.access.icon_menu = true;
                                    cx.notify();
                                });
                            }
                        }
                    })
                    .on_click(move |_, _, cx| {
                        let _ = toggle.update(cx, |this, cx| {
                            this.panes.access.icon_menu = true;
                            cx.notify();
                        });
                    });
                let submenu = open.then(|| {
                    popup::menu(cx)
                        .mr(px(-5.))
                        .when_some(locked, |menu, lock| {
                            menu.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .max_w(px(240.))
                                    .tw_sm()
                                    .opacity(0.64)
                                    .child(t(lock)),
                            )
                            .child(popup::separator(cx))
                        })
                        .children(panes::MACHINE_KINDS.iter().map(|(value, label)| {
                            let checked = *value == kind;
                            let stores = stores.clone();
                            let detected = detected_kind.clone();
                            let value = *value;
                            popup::item(SharedString::from(format!("machine-kind-{value}")), cx)
                                .when(checked, |d| d.bg(theme.foreground.opacity(0.08)))
                                .when(locked.is_some(), |d| d.opacity(0.64))
                                .child(
                                    machine_icon(value)
                                        .size(px(14.))
                                        .flex_none()
                                        .text_color(theme.muted_foreground),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(t(label)))
                                .when(value == detected_kind, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .tw_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(if has_detected {
                                                t_ctx("detected", "machine kind detected automatically")
                                            } else {
                                                t_ctx("default", "machine kind used when none is detected")
                                            }),
                                    )
                                })
                                .when(locked.is_none(), |d| {
                                    d.on_click(move |_, _, _| {
                                        let icon = if value == detected {
                                            Value::Null
                                        } else {
                                            json!(value)
                                        };
                                        patch(&stores, json!({"environmentIcon": icon}));
                                    })
                                })
                        }))
                });
                h_flex()
                    .flex_row_reverse()
                    .items_start()
                    .child(popup::menu(cx).child(sub_trigger))
                    .children(submenu)
            })
            .into_any_element()
    }

    fn render_clients_actions(&self, others: bool, cx: &mut Context<Self>) -> AnyElement {
        let access = &self.panes.access;
        let revoking = access.revoking_others;
        let others_enabled = !revoking && (access.snapshot.is_none() || others);
        h_flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .child(
                xs_button(
                    "access-use-in-another-app",
                    Some(Lucide::Plug),
                    jsx("Use in another app (MCP)"),
                    Variant::Outline,
                    true,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.panes.dialog = Some(PaneDialog::UseInAnotherApp);
                    this.panes.dialog_focus.focus(window, cx);
                    cx.notify();
                })),
            )
            .child(
                xs_button(
                    "access-revoke-others",
                    None,
                    t(if revoking {
                        "Revoking…"
                    } else {
                        "Revoke others"
                    }),
                    Variant::DestructiveOutline,
                    others_enabled,
                    cx,
                )
                .when(others_enabled, |b| {
                    b.on_click(cx.listener(|this, _, window, cx| {
                        let sessions = this.panes.access.client_sessions();
                        let revokes_devices = this.connect_devices().is_some_and(|d| !d.is_empty())
                            || sessions.iter().any(|session| {
                                session.get("current") != Some(&json!(true))
                                    && str_of(session, "subject") == Some(connect_devices::CLOUD_CONNECT_SUBJECT)
                            });
                        if revokes_devices {
                            this.request_connect_revoke(
                                t("Revoke all other clients?"),
                                connect_devices::Revoke::Others,
                                window,
                                cx,
                            );
                        } else {
                            this.revoke_others(cx);
                        }
                    }))
                }),
            )
            .child(
                xs_button(
                    "access-create-link",
                    Some(Lucide::Plus),
                    t("Create link"),
                    Variant::Primary,
                    true,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_create_link(window, cx))),
            )
            .into_any_element()
    }

    /// `ConnectionStatusDot`: an 8px dot in a 12px slot with a tooltip.
    fn status_dot(id: SharedString, color: Hsla, tooltip: String) -> AnyElement {
        div()
            .id(id)
            .size(px(12.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .tooltip(tip(tooltip))
            .child(div().size(px(8.)).rounded_full().bg(color))
            .into_any_element()
    }

    /// `AccessScopeSummary`: "N scopes", listing them on hover.
    fn scope_summary(id: SharedString, scopes: Vec<String>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let count = scopes.len();
        let foreground = theme.foreground;
        div()
            .id(id)
            .underline()
            .text_decoration_color(theme.border)
            .hover(move |s| s.text_color(foreground))
            .tooltip(move |window, cx| {
                let scopes = scopes.clone();
                gpui_kit::component::tooltip::Tooltip::element(move |_, cx| {
                    let foreground = cx.theme().foreground.opacity(0.85);
                    v_flex()
                        .max_w(px(320.))
                        .child(
                            div()
                                .mb_1()
                                .font_weight(FontWeight::MEDIUM)
                                .child(jsx("Granted scopes")),
                        )
                        .child(v_flex().gap_0p5().children(scopes.iter().map(|scope| {
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(foreground)
                                .child(scope.clone())
                        })))
                })
                .build(window, cx)
            })
            .child(t_with(
                "{count, plural, one {{count} scope} other {{count} scopes}}",
                &[("count", &crate::i18n::number(count))],
            ))
            .into_any_element()
    }

    fn render_pairing_link(&self, link: &Value, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let id = str_of(link, "id").unwrap_or_default().to_owned();
        let credential = self.panes.access.credentials.get(&id).cloned();
        let revoking = self.panes.access.revoking_link.as_deref() == Some(id.as_str());
        let can_revoke = self.panes.access.can("access:write");
        let now = chrono::Utc::now();
        let format = TimestampFormat::of(&self.stores.prefs.read(cx).prefs);
        let expires = str_of(link, "expiresAt").unwrap_or_default();
        let created = str_of(link, "createdAt").unwrap_or_default();
        let label = str_of(link, "label").map_or_else(|| t("Pairing link"), str::to_owned);
        let shareable = credential
            .as_deref()
            .and_then(|credential| self.shareable_pairing_url(credential));
        let note = match (&credential, &shareable) {
            (None, _) => Some(jsx("Create a new link to share from this client.")),
            (Some(_), None) => Some(jsx(
                "Copy the token and pair from another client using this backend's reachable host.",
            )),
            (Some(_), Some(_)) => None,
        };
        let share_open = self.panes.network.share_open.contains(&id);
        let share = shareable.as_ref().map(|_| {
            let toggle = id.clone();
            xs_button(
                SharedString::from(format!("share-link-{id}")),
                Some(Lucide::QrCode),
                jsx("Share"),
                Variant::Outline,
                true,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let open = &mut this.panes.network.share_open;
                if !open.remove(&toggle) {
                    open.insert(toggle.clone());
                }
                cx.notify();
            }))
        });
        let panel = credential
            .as_deref()
            .filter(|_| share_open && shareable.is_some())
            .and_then(|credential| self.render_share_panel(&id, credential, cx));
        let copy = credential.filter(|_| shareable.is_none()).map(|credential| {
            xs_button(
                SharedString::from(format!("copy-code-{id}")),
                None,
                t("Copy code"),
                Variant::Outline,
                true,
                cx,
            )
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(credential.clone()))
            })
        });
        let revoke_id = id.clone();
        let enabled = can_revoke && !revoking;
        v_flex().px_4().py_3().child(h_flex()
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
                            .gap(px(6.))
                            .child(Self::status_dot(
                                SharedString::from(format!("link-dot-{id}")),
                                extra.warning,
                                t_with("Link created at {time}", &[("time", &timestamp(created, format))]),
                            ))
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(label),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(
                                div()
                                    .id(SharedString::from(format!("link-expires-{id}")))
                                    .tooltip(tip(timestamp(expires, format)))
                                    .child(expires_in(expires, now)),
                            )
                            .child(" · ")
                            .child(Self::scope_summary(
                                SharedString::from(format!("link-scopes-{id}")),
                                record_scopes(link),
                                cx,
                            )),
                    )
                    .children(note.map(|note| {
                        div()
                            .tw_2xs()
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child(note)
                    })),
            )
            .child(
                h_flex().flex_none().gap_2().children(share).children(copy).child(
                    xs_button(
                        SharedString::from(format!("revoke-link-{id}")),
                        None,
                        t(if revoking { "Revoking…" } else { "Revoke" }),
                        Variant::DestructiveOutline,
                        enabled,
                        cx,
                    )
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.revoke_link(revoke_id.clone(), cx)
                        }))
                    }),
                ),
            ))
            .children(panel)
            .into_any_element()
    }

    fn render_client_session(&self, session: &Value, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let id = str_of(session, "sessionId").unwrap_or_default().to_owned();
        let current = session.get("current") == Some(&json!(true));
        let live = current || session.get("connected") == Some(&json!(true));
        let now = chrono::Utc::now();
        let format = TimestampFormat::of(&self.stores.prefs.read(cx).prefs);
        let last = str_of(session, "lastConnectedAt");
        let tooltip = match (live, last) {
            (true, Some(at)) => t_with("Connected for {duration}", &[("duration", &elapsed(at, now))]),
            (true, None) => t("Connected"),
            (false, Some(at)) => t_with("Last connected at {time}", &[("time", &timestamp(at, format))]),
            (false, None) => t("Not connected yet."),
        };
        let client = session.get("client").cloned().unwrap_or(Value::Null);
        let device = str_of(&client, "deviceType")
            .filter(|kind| *kind != "unknown")
            .map(|kind| {
                let mut chars = kind.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                    .unwrap_or_default()
            });
        let bits: Vec<String> = [
            device,
            str_of(&client, "os").map(str::to_owned),
            str_of(&client, "browser").map(str::to_owned),
            str_of(&client, "ipAddress").map(str::to_owned),
        ]
        .into_iter()
        .flatten()
        .collect();
        let label = str_of(&client, "label")
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let parts: Vec<&str> = [str_of(&client, "os"), str_of(&client, "browser")]
                    .into_iter()
                    .flatten()
                    .collect();
                if parts.is_empty() {
                    str_of(session, "subject").unwrap_or_default().to_owned()
                } else {
                    parts.join(" · ")
                }
            });
        let revoking = self.panes.access.revoking_client.as_deref() == Some(id.as_str());
        let enabled = self.panes.access.can("access:write") && !revoking;
        let revoke_id = id.clone();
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
                            .gap(px(6.))
                            .child(Self::status_dot(
                                SharedString::from(format!("client-dot-{id}")),
                                if live {
                                    extra.success_foreground
                                } else {
                                    theme.muted_foreground.opacity(0.3)
                                },
                                tooltip,
                            ))
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(label),
                            )
                            .when(current, |d| {
                                d.child(
                                    div()
                                        .px_1()
                                        .py_0p5()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(theme.border.opacity(0.5))
                                        .bg(theme.muted.opacity(0.5))
                                        .text_size(px(10.))
                                        .line_height(px(12.))
                                        .text_color(theme.muted_foreground.opacity(0.8))
                                        .child(t("This device")),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .when(!bits.is_empty(), |d| {
                                d.child(format!("{} · ", bits.join(" · ")))
                            })
                            .child(Self::scope_summary(
                                SharedString::from(format!("client-scopes-{id}")),
                                record_scopes(session),
                                cx,
                            )),
                    ),
            )
            .when(!current, |row| {
                row.child(
                    xs_button(
                        SharedString::from(format!("revoke-client-{id}")),
                        None,
                        t(if revoking { "Revoking…" } else { "Revoke" }),
                        Variant::DestructiveOutline,
                        enabled,
                        cx,
                    )
                    .when(enabled, |b| {
                        let connect_session = str_of(session, "subject") == Some(connect_devices::CLOUD_CONNECT_SUBJECT);
                        let name = crate::environment::approvals::device_name(session);
                        b.on_click(cx.listener(move |this, _, window, cx| {
                            if connect_session {
                                this.request_connect_revoke(
                                    t_with("Revoke {name}?", &[("name", &name)]),
                                    connect_devices::Revoke::Client(revoke_id.clone()),
                                    window,
                                    cx,
                                );
                            } else {
                                this.revoke_client(revoke_id.clone(), cx)
                            }
                        }))
                    }),
                )
            })
            .into_any_element()
    }

    /// `AuthorizedClientsHeaderAction`'s "Create pairing link" dialog.
    pub(super) fn render_create_link(
        &mut self,
        scopes: &[&'static str],
        creating: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let delegatable = self.panes.access.delegatable();
        let offered: Vec<&(&str, &str, &str)> = SCOPES
            .iter()
            .filter(|(scope, ..)| delegatable.iter().any(|d| d == scope))
            .collect();
        let selected: Vec<&str> = scopes
            .iter()
            .copied()
            .filter(|scope| delegatable.iter().any(|d| d == scope))
            .collect();
        let preset = |id: &'static str, label: &'static str, scopes: Vec<&'static str>| {
            let delegatable = delegatable.clone();
            xs_button(id, None, t(label), Variant::Outline, !creating, cx).when(!creating, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(PaneDialog::CreateLink {
                        scopes: current, ..
                    }) = &mut this.panes.dialog
                    {
                        *current = scopes
                            .iter()
                            .copied()
                            .filter(|scope| delegatable.iter().any(|d| d == scope))
                            .collect();
                    }
                    cx.notify();
                }))
            })
        };
        let rows = offered.iter().enumerate().map(|(index, (scope, title, description))| {
            let scope: &'static str = scope;
            let checked = scopes.contains(&scope);
            let hover = theme.muted.opacity(0.4);
            let warning = match scope {
                "terminal:operate" if selected.contains(&"terminal:operate") => Some(
                    "Terminal commands can read or change files within the server account’s permissions.",
                ),
                "relay:configure" if selected.contains(&"relay:configure") => {
                    Some("This client can change who can issue pairing credentials.")
                }
                _ => None,
            };
            h_flex()
                .id(SharedString::from(format!("pairing-scope-{scope}")))
                .items_start()
                .gap_3()
                .px_3()
                .py(px(10.))
                .when(index > 0, |d| d.border_t_1().border_color(theme.border.opacity(0.6)))
                .when(!creating, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                .child(checkbox(checked, cx).mt_0p5())
                .child(
                    v_flex()
                        .min_w_0()
                        .tw_xs()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(t(title)),
                        )
                        .child(
                            div()
                                .line_height(px(16.5))
                                .text_color(theme.muted_foreground)
                                .child(t(description)),
                        )
                        .children(warning.map(|text| div().text_color(extra.warning_foreground).child(t(text)))),
                )
                .when(!creating, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(PaneDialog::CreateLink { scopes, .. }) = &mut this.panes.dialog {
                            *scopes = toggle_scope(scopes, scope, !checked);
                        }
                        cx.notify();
                    }))
                })
        });
        let status = if selected.is_empty() {
            Some((theme.danger, jsx("Select at least one permission.")))
        } else if selected.contains(&"access:write") {
            Some((
                extra.warning_foreground,
                jsx("This client can create or revoke access for other devices."),
            ))
        } else {
            None
        };
        let can_create = !creating && !selected.is_empty();
        dialog::popup("create-link-popup", 448., cx)
            .child(
                v_flex()
                    .gap_2()
                    .px_6()
                    .pt_6()
                    .pb_3()
                    .child(
                        div()
                            .tw(20., 27.5)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(jsx("Create pairing link")),
                    )
                    .child(div().tw_sm().text_color(theme.muted_foreground).child(
                        jsx("Generate a one-time link that another device can use to pair with this backend as an authorized client."),
                    )),
            )
            .child(
                v_flex()
                    .id("create-link-panel")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pt_1()
                    .pb_1()
                    .gap_4()
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .mb(px(6.))
                                    .tw_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(jsx("Client label (optional)")),
                            )
                            .child(panes::wide_input(&self.panes.pairing_label, cx)),
                    )
                    .child(
                        v_flex()
                            .gap_3()
                            .child(
                                h_flex()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        v_flex()
                                            .tw_xs()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.foreground)
                                                    .child(t("Permissions")),
                                            )
                                            .child(
                                                div()
                                                    .text_color(theme.muted_foreground)
                                                    .child(jsx("Limit what the paired client can do.")),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_1()
                                            .child(preset(
                                                "pairing-read-only",
                                                "Read only",
                                                READ_ONLY_SCOPES.to_vec(),
                                            ))
                                            .child(preset(
                                                "pairing-standard",
                                                "Standard",
                                                standard_scopes(),
                                            )),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(theme.input)
                                    .bg(theme.muted.opacity(0.25))
                                    .overflow_hidden()
                                    .children(rows),
                            )
                            .children(status.map(|(color, text)| {
                                div().tw_xs().text_color(color).child(text)
                            })),
                    ),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .px_6()
                    .py_4()
                    .child(
                        dialog::button_with(
                            "create-link-cancel",
                            None,
                            t("Cancel"),
                            Variant::Outline,
                            !creating,
                            cx,
                        )
                        .when(!creating, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| {
                                this.close_pane_dialog(window, cx)
                            }))
                        }),
                    )
                    .child(
                        dialog::button_with(
                            "create-link-confirm",
                            None,
                            t(if creating { "Creating…" } else { "Create link" }),
                            Variant::Primary,
                            can_create,
                            cx,
                        )
                        .when(can_create, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| this.create_pairing_link(window, cx)))
                        }),
                    ),
            )
            .child(
                dialog::close_button("create-link-close", cx).on_click(cx.listener(
                    |this, _, window, cx| this.close_pane_dialog(window, cx),
                )),
            )
            .into_any_element()
    }

    /// `UseInAnotherAppDialog` in a build without T3 Connect: the wizard's gate message.
    pub(super) fn render_use_in_another_app(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let label = self.environment_label(cx);
        let ring = if theme.is_dark() {
            white().opacity(0.05)
        } else {
            black().opacity(0.05)
        };
        dialog::popup("use-in-another-app-popup", 576., cx)
            .child(
                v_flex().px_6().pt_6().pb_3().child(
                    div()
                        .pr_8()
                        .tw(20., 27.5)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{} · {label}", t("Use T3 Code in another app (MCP)"))),
                ),
            )
            .child(
                v_flex()
                    .px_6()
                    .py_5()
                    .gap_3()
                    .rounded_b(px(15.))
                    .border_t_1()
                    .border_color(ring)
                    .bg(if theme.is_dark() {
                        white().opacity(0.02)
                    } else {
                        theme.background.opacity(0.8)
                    })
                    .child(
                        div()
                            .tw_base()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("T3 Connect is not available in this build.")),
                    ),
            )
            .child(
                dialog::close_button("use-in-another-app-close", cx).on_click(
                    cx.listener(|this, _, window, cx| this.close_pane_dialog(window, cx)),
                ),
            )
            .into_any_element()
    }
}

/// `ui/checkbox.tsx`: a 16px box in the input border, filled with a check while checked.
pub(super) fn checkbox(checked: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_4()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if checked { theme.primary } else { theme.input })
        .bg(if checked {
            theme.primary
        } else {
            theme.background
        })
        .when(!checked, |d| d.shadow(kit::shadow_xs()))
        .when(checked, |d| {
            d.child(
                lucide(Lucide::Check)
                    .size_3()
                    .text_color(theme.primary_foreground),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::{AccessState, expires_in, grants, summary, toggle_scope};
    use serde_json::json;

    #[test]
    fn folds_access_deltas_into_the_snapshot() {
        let mut state = AccessState::default();
        state.fold(&json!({"type": "snapshot", "payload": {"pairingLinks": [], "clientSessions": [{"sessionId": "a"}]}}));
        state.fold(&json!({"type": "clientUpserted", "payload": {"sessionId": "b"}}));
        state.fold(
            &json!({"type": "clientUpserted", "payload": {"sessionId": "b", "connected": true}}),
        );
        state.fold(&json!({"type": "pairingLinkUpserted", "payload": {"id": "l"}}));
        state.fold(&json!({"type": "clientRemoved", "payload": {"sessionId": "a"}}));
        let snapshot = state.snapshot.unwrap();
        assert_eq!(
            snapshot["clientSessions"],
            json!([{"sessionId": "b", "connected": true}])
        );
        assert_eq!(snapshot["pairingLinks"], json!([{"id": "l"}]));
    }

    #[test]
    fn legacy_sessions_imply_split_scopes() {
        let legacy =
            json!({"authenticated": true, "scopes": ["orchestration:operate"], "auth": {}});
        assert!(grants(&legacy, "settings:write"));
        assert!(!grants(&legacy, "access:read"));
        let exact = json!({"authenticated": true, "scopes": ["orchestration:operate"], "permissions": ["access:read"]});
        assert!(grants(&exact, "access:read"));
        assert!(!grants(&exact, "settings:write"));
    }

    #[test]
    fn terminal_operate_keeps_terminal_read() {
        assert_eq!(
            toggle_scope(&[], "terminal:operate", true),
            ["terminal:operate", "terminal:read"]
        );
        assert!(
            toggle_scope(
                &["terminal:read", "terminal:operate"],
                "terminal:read",
                false
            )
            .is_empty()
        );
    }

    #[test]
    fn labels_match_the_web() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .to_utc();
        assert_eq!(expires_in("2026-01-01T00:04:59Z", now), "Expires in 4m 59s");
        assert_eq!(expires_in("2026-01-01T00:05:00Z", now), "Expires in 5m");
        assert_eq!(expires_in("2026-01-01T02:00:30Z", now), "Expires in 2h 30s");
        assert_eq!(expires_in("2025-12-31T00:00:00Z", now), "Expired");
        assert_eq!(summary(2, 0), "2 clients");
        assert_eq!(summary(1, 1), "1 client · 1 pairing link");
    }
}
