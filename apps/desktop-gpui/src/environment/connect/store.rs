//! What T3 Connect keeps on disk: the DPoP key, the cloud sign-in, and the relay and environment
//! tokens minted with them (`ManagedRelayAccessTokenStore`, `RemoteDpopAccessTokenStore`). It sits
//! beside the environment catalog, which holds the paired credentials, with the same private file
//! mode.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The CLI's `PersistedToken`, plus the account it belongs to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSession {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_epoch_ms: i64,
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
}

/// `ManagedRelayAccessTokenCacheEntry`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayToken {
    pub account_id: String,
    pub relay_url: String,
    pub thumbprint: String,
    pub scopes: Vec<String>,
    pub access_token: String,
    pub expires_at_millis: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub http_base_url: String,
    pub ws_base_url: String,
}

/// `RemoteDpopAccessToken`: an environment session minted through T3 Connect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentToken {
    pub environment_id: String,
    pub account_id: String,
    pub label: String,
    pub endpoint: Endpoint,
    pub access_token: String,
    pub expires_at_epoch_ms: i64,
    pub dpop_thumbprint: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpop_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<CloudSession>,
    #[serde(default)]
    pub relay_tokens: Vec<RelayToken>,
    #[serde(default)]
    pub environment_tokens: Vec<EnvironmentToken>,
    /// Per environment, the newest T3 Connect device approval this client has announced.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub seen_devices: std::collections::HashMap<String, i64>,
}

pub fn path() -> Option<PathBuf> {
    Some(crate::environment::catalog::prefs_dir()?.join("connect.json"))
}

impl Document {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            crate::environment::catalog::write_private(path, &bytes);
        }
    }

    /// Signing out drops every credential the account minted; the device key stays, so a host
    /// that approved this device still trusts it after the next sign-in.
    pub fn sign_out(&mut self) {
        self.session = None;
        self.relay_tokens.clear();
        self.environment_tokens.clear();
    }

    pub fn environment_token(&self, environment_id: &str) -> Option<&EnvironmentToken> {
        self.environment_tokens
            .iter()
            .find(|t| t.environment_id == environment_id)
    }

    pub fn put_environment_token(&mut self, token: EnvironmentToken) {
        self.environment_tokens
            .retain(|t| t.environment_id != token.environment_id);
        self.environment_tokens.push(token);
    }

    /// Removes the environment's token only while it is still `access_token`, so a late
    /// rejection cannot remove a newer credential.
    pub fn remove_environment_token(&mut self, environment_id: &str, access_token: &str) {
        self.environment_tokens
            .retain(|t| !(t.environment_id == environment_id && t.access_token == access_token));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_token_is_removed_only_while_current() {
        let token = |access: &str| EnvironmentToken {
            environment_id: "env".into(),
            account_id: "user_1".into(),
            label: "Box".into(),
            endpoint: Endpoint {
                http_base_url: "https://box.t3.codes/".into(),
                ws_base_url: "wss://box.t3.codes/".into(),
            },
            access_token: access.into(),
            expires_at_epoch_ms: 1,
            dpop_thumbprint: "t".into(),
        };
        let mut document = Document::default();
        document.put_environment_token(token("old"));
        document.put_environment_token(token("new"));
        assert_eq!(document.environment_tokens.len(), 1);
        document.remove_environment_token("env", "old");
        assert_eq!(document.environment_token("env").unwrap().access_token, "new");
        document.remove_environment_token("env", "new");
        assert!(document.environment_token("env").is_none());
    }

    #[test]
    fn signing_out_keeps_the_device_key() {
        let mut document = Document {
            dpop_key: Some("key".into()),
            session: Some(CloudSession {
                access_token: "a".into(),
                refresh_token: "r".into(),
                expires_at_epoch_ms: 0,
                account_id: "user_1".into(),
                identity: None,
            }),
            ..Default::default()
        };
        document.sign_out();
        assert!(document.session.is_none());
        assert_eq!(document.dpop_key.as_deref(), Some("key"));
        let json = serde_json::to_string(&document).unwrap();
        let back: Document = serde_json::from_str(&json).unwrap();
        assert_eq!(back, document);
    }
}
