//! The saved environments (`ConnectionCatalogDocument` in `platform/storageDocument.ts`): each
//! environment's routes, preferred first, with the credential each direct route was paired with,
//! and whether it is switched on. The web keeps this in IndexedDB; this client keeps it in a JSON
//! file next to its preferences, readable by this user only.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SavedRoute {
    /// `BearerConnectionTarget` with its profile and credential: a direct address paired with a
    /// pairing code.
    #[serde(rename = "bearer", rename_all = "camelCase")]
    Bearer {
        connection_id: String,
        http_base_url: String,
        ws_base_url: String,
        token: String,
        /// `network: "tailscale"`: found on the server's Tailscale interface.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tailscale: bool,
    },
    /// `RelayConnectionTarget`: reached through T3 Connect with a cloud sign-in.
    #[serde(rename = "relay")]
    Relay,
}

impl SavedRoute {
    /// `connectionRouteId`.
    pub fn id(&self) -> &str {
        match self {
            SavedRoute::Bearer { connection_id, .. } => connection_id,
            SavedRoute::Relay => super::pairing::RELAY_ROUTE_ID,
        }
    }

    pub fn http_base_url(&self) -> Option<&str> {
        match self {
            SavedRoute::Bearer { http_base_url, .. } => Some(http_base_url),
            SavedRoute::Relay => None,
        }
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
    pub fn relay_managed(&self) -> bool {
        self.routes.iter().any(|r| matches!(r, SavedRoute::Relay))
    }

    /// Whether some route can be dialled without a T3 Connect sign-in.
    pub fn has_direct_route(&self) -> bool {
        self.routes.iter().any(|r| matches!(r, SavedRoute::Bearer { .. }))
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

fn path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        return Some(PathBuf::from(dir).join("environments.json"));
    }
    Some(dirs::config_dir()?.join("t3code-gpui").join("environments.json"))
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
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(bytes) = serde_json::to_vec_pretty(self) else {
            return;
        };
        // Written whole and renamed, so a crash never leaves half a credential file.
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
            .and_then(|mut file| std::io::Write::write_all(&mut file, &bytes));
        if written.is_ok() {
            let _ = std::fs::rename(&temp, &path);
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

    /// `removeRoute`; the last route stays (`canRemoveRoute`).
    pub fn remove_route(&mut self, environment_id: &str, route_id: &str) -> bool {
        let Some(environment) = self.get_mut(environment_id) else {
            return false;
        };
        if !super::routes::can_remove_route(&environment.routes) {
            return false;
        }
        let before = environment.routes.len();
        environment.routes.retain(|r| r.id() != route_id);
        environment.routes.len() != before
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
        SavedRoute::Bearer {
            connection_id: id.into(),
            http_base_url: url.into(),
            ws_base_url: url.replace("http", "ws"),
            token: "secret".into(),
            tailscale: false,
        }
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
        let mut catalog = Catalog::default();
        catalog.local_environment_enabled = false;
        catalog.register(environment(vec![bearer("a", "http://192.168.1.2/"), SavedRoute::Relay]));
        let json = serde_json::to_value(&catalog).unwrap();
        assert_eq!(json["environments"][0]["routes"][1], serde_json::json!({"kind": "relay"}));
        let back: Catalog = serde_json::from_value(json).unwrap();
        assert_eq!(back, catalog);
        let empty: Catalog = serde_json::from_str("{}").unwrap();
        assert!(empty.local_environment_enabled);
    }
}
