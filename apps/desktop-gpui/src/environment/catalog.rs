//! The saved environments (`ConnectionCatalogDocument` in `platform/storageDocument.ts`): each
//! environment's routes, preferred first, with the credential each direct route was paired with,
//! and whether it is switched on. The web keeps this in IndexedDB; this client keeps it in a JSON
//! file next to its preferences, readable by this user only.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

/// `DpopConnectionCredential`: a token bound to this device's DPoP key, which the host renews
/// while the device uses it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DpopCredential {
    pub access_token: String,
    pub expires_at_epoch_ms: i64,
}

/// `DesktopSshEnvironmentTarget`: an SSH host as `ssh -G` resolves it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTarget {
    pub alias: String,
    pub hostname: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SavedRoute {
    /// `BearerConnectionTarget` with its profile and credential: a direct address paired with a
    /// pairing code, or learned from the server's `directEndpoints`.
    #[serde(rename = "bearer", rename_all = "camelCase")]
    Bearer {
        connection_id: String,
        http_base_url: String,
        ws_base_url: String,
        /// The paired bearer token. Empty on a learned route, which borrows the credential of
        /// the route it was learned over (`credentialConnectionId`).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        token: String,
        /// `network: "tailscale"`: found on the server's Tailscale interface.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tailscale: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        learned: bool,
        /// `authorization: "t3-connect"`: authorized with a T3 Connect token.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        t3_connect: bool,
        /// Paired with this device's DPoP key instead of a bearer token.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dpop: Option<DpopCredential>,
    },
    /// `RelayConnectionTarget`: reached through T3 Connect with a cloud sign-in.
    #[serde(rename = "relay")]
    Relay,
    /// `SshConnectionTarget`: a server this app starts over SSH and reaches through a forward,
    /// with the token from pairing over SSH that later connects reuse.
    #[serde(rename = "ssh", rename_all = "camelCase")]
    Ssh {
        connection_id: String,
        target: SshTarget,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        token: String,
    },
}

impl SavedRoute {
    /// A direct route paired with a bearer token.
    pub fn bearer(connection_id: String, http_base_url: String, ws_base_url: String, token: String) -> Self {
        SavedRoute::Bearer {
            connection_id,
            http_base_url,
            ws_base_url,
            token,
            tailscale: false,
            learned: false,
            t3_connect: false,
            dpop: None,
        }
    }

    /// `connectionRouteId`.
    pub fn id(&self) -> &str {
        match self {
            SavedRoute::Bearer { connection_id, .. } | SavedRoute::Ssh { connection_id, .. } => {
                connection_id
            }
            SavedRoute::Relay => super::pairing::RELAY_ROUTE_ID,
        }
    }

    /// `routeHttpBaseUrl`.
    pub fn http_base_url(&self) -> Option<&str> {
        match self {
            SavedRoute::Bearer { http_base_url, .. } => Some(http_base_url),
            SavedRoute::Relay | SavedRoute::Ssh { .. } => None,
        }
    }

    pub fn is_learned(&self) -> bool {
        matches!(self, SavedRoute::Bearer { learned: true, .. })
    }

    /// `isRelayLearnedRoute`.
    pub fn is_relay_learned(&self) -> bool {
        matches!(
            self,
            SavedRoute::Bearer {
                learned: true,
                t3_connect: true,
                ..
            }
        )
    }
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedEnvironment {
    pub environment_id: String,
    pub label: String,
    pub routes: Vec<SavedRoute>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The server's `ExecutionEnvironmentDescriptor` when it was last seen, so the list can name
    /// its machine and version while it is offline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descriptor: Option<Value>,
}

impl SavedEnvironment {
    /// `hasRelayRoute`.
    pub fn relay_managed(&self) -> bool {
        self.routes.iter().any(|r| matches!(r, SavedRoute::Relay))
    }

    /// `hasSavedBearerRoute`: learned routes alone must not make a relay environment
    /// retryable by hand.
    pub fn has_direct_route(&self) -> bool {
        self.routes
            .iter()
            .any(|r| matches!(r, SavedRoute::Bearer { learned: false, .. }))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    /// The desktop app's `localEnvironmentEnabled`: off, agents only run on remotes.
    #[serde(default = "yes")]
    pub local_environment_enabled: bool,
    #[serde(default)]
    pub environments: Vec<SavedEnvironment>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            local_environment_enabled: true,
            environments: Vec::new(),
        }
    }
}

/// Where this client keeps its preferences and credentials.
pub(crate) fn prefs_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        return Some(PathBuf::from(dir));
    }
    Some(dirs::config_dir()?.join("t3code-gpui"))
}

fn path() -> Option<PathBuf> {
    Some(prefs_dir()?.join("environments.json"))
}

/// Writes a credential file whole, readable by this user only, and renames it into place, so a
/// crash never leaves half a credential file.
pub(crate) fn write_private(path: &std::path::Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let temp = path.with_extension("json.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options
        .open(&temp)
        .and_then(|mut file| std::io::Write::write_all(&mut file, bytes));
    if written.is_ok() {
        let _ = std::fs::rename(&temp, path);
    }
}

impl Catalog {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = path() else { return };
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            write_private(&path, &bytes);
        }
    }

    pub fn get(&self, environment_id: &str) -> Option<&SavedEnvironment> {
        self.environments
            .iter()
            .find(|e| e.environment_id == environment_id)
    }

    fn get_mut(&mut self, environment_id: &str) -> Option<&mut SavedEnvironment> {
        self.environments
            .iter_mut()
            .find(|e| e.environment_id == environment_id)
    }

    /// `registry.register`: a new environment goes last; a known one gains the route (replacing
    /// the one with its id) and keeps its place, label and switch.
    pub fn register(&mut self, environment: SavedEnvironment) -> bool {
        match self.get_mut(&environment.environment_id) {
            Some(existing) => {
                for route in environment.routes {
                    super::routes::upsert_route(&mut existing.routes, route);
                }
                if environment.descriptor.is_some() {
                    existing.descriptor = environment.descriptor;
                }
                existing.enabled = true;
                false
            }
            None => {
                self.environments.push(environment);
                true
            }
        }
    }

    /// `removeConnectionFromCatalog`: the environment and its credentials go together.
    pub fn remove(&mut self, environment_id: &str) {
        self.environments
            .retain(|e| e.environment_id != environment_id);
    }

    pub fn set_enabled(&mut self, environment_id: &str, enabled: bool) -> bool {
        match self.get_mut(environment_id) {
            Some(environment) if environment.enabled != enabled => {
                environment.enabled = enabled;
                true
            }
            _ => false,
        }
    }

    pub fn rename(&mut self, environment_id: &str, label: &str) -> bool {
        let label = label.trim();
        match self.get_mut(environment_id) {
            Some(environment) if !label.is_empty() && environment.label != label => {
                environment.label = label.to_owned();
                true
            }
            _ => false,
        }
    }

    /// `removeRoute`: the route and the learned routes that borrow its credential. A removal
    /// that would leave no route is refused (`canRemoveRoute`).
    pub fn remove_route(&mut self, environment_id: &str, route_id: &str) -> bool {
        let Some(environment) = self.get_mut(environment_id) else {
            return false;
        };
        let next = super::routes::routes_after_removing(&environment.routes, route_id);
        if next.is_empty() || next.len() == environment.routes.len() {
            return false;
        }
        environment.routes = next;
        true
    }

    /// `learnRoutes`: saves the routes `mergeLearnedRoutes` returned.
    pub fn set_routes(&mut self, environment_id: &str, routes: Vec<SavedRoute>) -> bool {
        match self.get_mut(environment_id) {
            Some(environment) if !routes.is_empty() && environment.routes != routes => {
                environment.routes = routes;
                true
            }
            _ => false,
        }
    }

    /// `reorderRoutes`: the routes in the given order; unknown ids are ignored.
    pub fn reorder_routes(&mut self, environment_id: &str, route_ids: &[String]) -> bool {
        let Some(environment) = self.get_mut(environment_id) else {
            return false;
        };
        let mut next: Vec<SavedRoute> = route_ids
            .iter()
            .filter_map(|id| environment.routes.iter().find(|r| r.id() == id).cloned())
            .collect();
        for route in &environment.routes {
            if !next.iter().any(|r| r.id() == route.id()) {
                next.push(route.clone());
            }
        }
        let changed = next != environment.routes;
        environment.routes = next;
        changed
    }

    pub fn set_descriptor(&mut self, environment_id: &str, descriptor: Value) {
        if let Some(environment) = self.get_mut(environment_id) {
            environment.descriptor = Some(descriptor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bearer(id: &str, url: &str) -> SavedRoute {
        SavedRoute::bearer(id.into(), url.into(), url.replace("http", "ws"), "secret".into())
    }

    fn environment(routes: Vec<SavedRoute>) -> SavedEnvironment {
        SavedEnvironment {
            environment_id: "env".into(),
            label: "Box".into(),
            routes,
            enabled: true,
            descriptor: None,
        }
    }

    #[test]
    fn registering_again_adds_a_route_and_keeps_the_place() {
        let mut catalog = Catalog::default();
        assert!(catalog.register(environment(vec![bearer("a", "https://box.example.com/")])));
        catalog.set_enabled("env", false);
        assert!(!catalog.register(environment(vec![bearer("b", "http://192.168.1.2/")])));
        let saved = catalog.get("env").unwrap();
        assert_eq!(saved.routes.len(), 2);
        assert_eq!(saved.routes[0].id(), "b", "a LAN route goes before a public one");
        assert!(saved.enabled, "pairing again switches it back on");
    }

    #[test]
    fn routes_reorder_and_the_last_one_stays() {
        let mut catalog = Catalog::default();
        catalog.register(environment(vec![
            bearer("a", "http://192.168.1.2/"),
            bearer("b", "https://box.example.com/"),
        ]));
        assert!(catalog.reorder_routes("env", &["b".into(), "a".into()]));
        assert_eq!(catalog.get("env").unwrap().routes[0].id(), "b");
        assert!(catalog.remove_route("env", "b"));
        assert!(!catalog.remove_route("env", "a"));
        assert_eq!(catalog.get("env").unwrap().routes.len(), 1);
    }

    #[test]
    fn the_document_round_trips() {
        let mut catalog = Catalog {
            local_environment_enabled: false,
            ..Default::default()
        };
        catalog.register(environment(vec![bearer("a", "http://192.168.1.2/"), SavedRoute::Relay]));
        let json = serde_json::to_value(&catalog).unwrap();
        assert_eq!(json["environments"][0]["routes"][1], serde_json::json!({"kind": "relay"}));
        let back: Catalog = serde_json::from_value(json).unwrap();
        assert_eq!(back, catalog);
        let empty: Catalog = serde_json::from_str("{}").unwrap();
        assert!(empty.local_environment_enabled);
    }
}
