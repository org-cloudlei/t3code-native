//! Pull request sharing (`connection/pullRequestRoutingPermissions.ts`): which machines this device
//! trusts to answer each other's pull request reads and actions. Trust belongs to the saved
//! endpoints, never to an environment id a server advertises alone.

use super::catalog::SavedRoute;
use crate::i18n::{t_ctx, t_with};
use serde::{Deserialize, Serialize};

/// `PullRequestRoutingPermission`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Permission {
    #[default]
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "read")]
    Read,
    #[serde(rename = "read-write")]
    ReadWrite,
}

impl Permission {
    pub const ALL: [Permission; 3] = [Permission::Off, Permission::Read, Permission::ReadWrite];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Off => "off",
            Permission::Read => "read",
            Permission::ReadWrite => "read-write",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == value)
    }

    pub fn label(self) -> String {
        match self {
            Permission::Off => t_ctx("Off", "pull request routing permission"),
            Permission::Read => crate::i18n::t("Read PRs"),
            Permission::ReadWrite => crate::i18n::t("Read and act"),
        }
    }
}

/// `StoredPullRequestRoutingPermission`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stored {
    pub environment_id: String,
    pub connection_key: String,
    pub permission: Permission,
}

fn http_and_ws(http: &str, ws: &str) -> Option<[String; 2]> {
    let http = url::Url::parse(http).ok()?;
    let ws = url::Url::parse(ws).ok()?;
    let credentials = |url: &url::Url| !url.username().is_empty() || url.password().is_some();
    if !matches!(http.scheme(), "http" | "https")
        || !matches!(ws.scheme(), "ws" | "wss")
        || credentials(&http)
        || credentials(&ws)
    {
        return None;
    }
    Some([http, ws].map(|url| url.as_str().trim_end_matches('/').to_owned()))
}

fn route_key(environment_id: &str, route: &SavedRoute) -> Option<String> {
    let key = match route {
        SavedRoute::Relay => serde_json::json!(["RelayConnectionTarget", environment_id]),
        SavedRoute::Ssh { target, .. } => serde_json::json!([
            "SshConnectionTarget",
            environment_id,
            target.alias,
            target.hostname,
            target.username,
            target.port,
        ]),
        SavedRoute::Bearer { http_base_url, ws_base_url, .. } => {
            let [http, ws] = http_and_ws(http_base_url, ws_base_url)?;
            serde_json::json!(["BearerConnectionTarget", environment_id, http, ws])
        }
    };
    Some(key.to_string())
}

/// `pullRequestRoutingConnectionKey` for a saved environment. Learned routes borrow another
/// route's credential, so they never change the key; several routes key as a sorted set, so
/// reordering keeps trust and adding or changing an address revokes it.
pub fn connection_key(environment_id: &str, routes: &[SavedRoute]) -> Option<String> {
    let routes: Vec<&SavedRoute> = routes.iter().filter(|r| !r.is_learned()).collect();
    if let [route] = routes.as_slice() {
        return route_key(environment_id, route);
    }
    let mut keys = routes
        .iter()
        .map(|route| route_key(environment_id, route))
        .collect::<Option<Vec<_>>>()?;
    keys.sort();
    Some(serde_json::Value::from(keys).to_string())
}

/// The key of this app's own server (`PrimaryConnectionTarget`), once it named itself.
pub fn primary_key(environment_id: &str, http_base: &str) -> Option<String> {
    let ws = http_base.replacen("http", "ws", 1);
    let [http, ws] = http_and_ws(http_base, &ws)?;
    Some(serde_json::json!(["PrimaryConnectionTarget", environment_id, http, ws]).to_string())
}

/// `pullRequestRoutingPermissionFor`.
pub fn permission_for(key: Option<&str>, permissions: &[Stored]) -> Permission {
    key.and_then(|key| permissions.iter().find(|p| p.connection_key == key))
        .map_or(Permission::Off, |p| p.permission)
}

/// `PullRequestRoutingPermissions.set`: one entry per environment, none for "off".
pub fn set(permissions: &mut Vec<Stored>, environment_id: &str, key: &str, permission: Permission) -> bool {
    let before = permissions.clone();
    permissions.retain(|p| p.environment_id != environment_id);
    if permission != Permission::Off {
        permissions.push(Stored {
            environment_id: environment_id.to_owned(),
            connection_key: key.to_owned(),
            permission,
        });
    }
    *permissions != before
}

/// `PullRequestRoutingPermissions.forget`.
pub fn forget(permissions: &mut Vec<Stored>, environment_id: &str) -> bool {
    let before = permissions.len();
    permissions.retain(|p| p.environment_id != environment_id);
    permissions.len() != before
}

/// `summarizePullRequestRouting`: "A, B read and act · C read PRs", or None when all are off.
pub fn summarize(entries: &[(String, Permission)]) -> Option<String> {
    let groups: Vec<String> = [
        (Permission::ReadWrite, "{machines} read and act"),
        (Permission::Read, "{machines} read PRs"),
    ]
    .into_iter()
    .filter_map(|(permission, message)| {
        let labels: Vec<&str> = entries
            .iter()
            .filter(|(_, p)| *p == permission)
            .map(|(label, _)| label.as_str())
            .collect();
        (!labels.is_empty()).then(|| t_with(message, &[("machines", &labels.join(", "))]))
    })
    .collect();
    (!groups.is_empty()).then(|| groups.join(" · "))
}

/// What the client's router needs of one environment: whether it is usable for routing at all
/// (switched on and supported) and how far this device trusts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trust {
    pub permission: Permission,
    /// `isLocal`: its address is loopback on this machine.
    pub local: bool,
}

/// `isLocal`.
pub fn is_loopback(http_base: Option<&str>) -> bool {
    http_base
        .and_then(|url| url::Url::parse(url).ok())
        .and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::catalog::SshTarget;

    fn bearer(id: &str, url: &str) -> SavedRoute {
        SavedRoute::bearer(id.into(), url.into(), url.replace("http", "ws"), "secret".into())
    }

    #[test]
    fn keys_cover_the_saved_addresses_in_any_order() {
        let a = bearer("a", "http://192.168.1.2:3773/");
        let b = bearer("b", "https://box.example.com/");
        let one = connection_key("env", std::slice::from_ref(&a)).unwrap();
        assert_eq!(
            one,
            r#"["BearerConnectionTarget","env","http://192.168.1.2:3773","ws://192.168.1.2:3773"]"#
        );
        let both = connection_key("env", &[a.clone(), b.clone()]);
        assert_eq!(both, connection_key("env", &[b.clone(), a.clone()]), "reordering keeps trust");
        assert_ne!(both, Some(one.clone()), "adding an address revokes it");
        let mut learned = bearer("l", "http://10.0.0.2/");
        if let SavedRoute::Bearer { learned: flag, .. } = &mut learned {
            *flag = true;
        }
        assert_eq!(
            connection_key("env", &[a.clone(), learned]),
            Some(one),
            "a learned route keeps the key"
        );
    }

    #[test]
    fn credentials_in_an_address_or_odd_schemes_have_no_key() {
        assert_eq!(connection_key("env", &[bearer("a", "http://user:pw@box/")]), None);
        assert_eq!(
            connection_key("env", &[SavedRoute::bearer("a".into(), "ftp://box/".into(), "ws://box/".into(), String::new())]),
            None
        );
        // One route without a key leaves the whole set without one.
        assert_eq!(
            connection_key("env", &[bearer("a", "http://box/"), bearer("b", "http://u:p@box2/")]),
            None
        );
    }

    #[test]
    fn relay_and_ssh_routes_key_by_what_identifies_them() {
        assert_eq!(
            connection_key("env", &[SavedRoute::Relay]).unwrap(),
            r#"["RelayConnectionTarget","env"]"#
        );
        let ssh = SavedRoute::Ssh {
            connection_id: "ssh:1".into(),
            target: SshTarget {
                alias: "devbox".into(),
                hostname: "10.0.0.5".into(),
                username: None,
                port: Some(22),
            },
            token: String::new(),
        };
        assert_eq!(
            connection_key("env", &[ssh]).unwrap(),
            r#"["SshConnectionTarget","env","devbox","10.0.0.5",null,22]"#
        );
    }

    #[test]
    fn permissions_follow_the_key_and_off_is_not_stored() {
        let mut permissions = Vec::new();
        assert!(set(&mut permissions, "env", "k1", Permission::Read));
        assert_eq!(permission_for(Some("k1"), &permissions), Permission::Read);
        assert_eq!(permission_for(Some("k2"), &permissions), Permission::Off, "a changed address");
        assert_eq!(permission_for(None, &permissions), Permission::Off);
        assert!(set(&mut permissions, "env", "k1", Permission::ReadWrite));
        assert_eq!(permissions.len(), 1);
        assert!(set(&mut permissions, "env", "k1", Permission::Off));
        assert!(permissions.is_empty());
        set(&mut permissions, "env", "k1", Permission::Read);
        assert!(forget(&mut permissions, "env"));
        assert!(!forget(&mut permissions, "env"));
    }

    #[test]
    fn the_summary_groups_machines_by_permission() {
        let entries = vec![
            ("Mac".to_owned(), Permission::Read),
            ("Box".to_owned(), Permission::ReadWrite),
            ("Pi".to_owned(), Permission::ReadWrite),
            ("Old".to_owned(), Permission::Off),
        ];
        assert_eq!(summarize(&entries).unwrap(), "Box, Pi read and act · Mac read PRs");
        assert_eq!(summarize(&entries[3..]), None);
    }

    #[test]
    fn the_stored_form_matches_the_web() {
        let stored = Stored {
            environment_id: "env".into(),
            connection_key: "k".into(),
            permission: Permission::ReadWrite,
        };
        assert_eq!(
            serde_json::to_value(&stored).unwrap(),
            serde_json::json!({"environmentId": "env", "connectionKey": "k", "permission": "read-write"})
        );
        assert!(is_loopback(Some("http://127.0.0.1:3773/")));
        assert!(!is_loopback(Some("https://box.example.com/")));
        assert!(!is_loopback(None));
    }
}
