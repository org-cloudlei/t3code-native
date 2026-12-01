//! T3 Connect on this device (`packages/client-runtime/src/relay`, `authorization/service.ts`):
//! the cloud sign-in, the DPoP key that binds every relay and environment token to this device,
//! the relay's environment listing, and the relay route's environment sessions.
//!
//! The Electron app signs in through Clerk's JS bridge. This client has no browser engine, so it
//! signs in the way `t3 connect login` does: the hosted `/connect` page in the system browser,
//! then Clerk's PKCE OAuth client over a loopback callback. The relay accepts both tokens.

pub mod authorize;
pub mod dpop;
pub mod relay;
pub mod session;
pub mod store;

use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// The build's T3 Connect endpoints (`hasCloudPublicConfig`); a runtime variable of the same name
/// overrides each, as the CLI's config does.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub relay_url: String,
    /// Clerk's Frontend API origin, from the publishable key.
    pub clerk_url: String,
    pub client_id: String,
    pub hosted_app_url: String,
}

fn value(name: &str, build: Option<&'static str>) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| build.map(str::to_owned))
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// `normalizeSecureRelayUrl`: an HTTPS origin with no credentials, query, fragment or path.
pub fn normalize_secure_relay_url(value: &str) -> Option<String> {
    let url = url::Url::parse(value.trim()).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.path().chars().all(|c| c == '/')
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

/// `clerkFrontendApiUrlFromPublishableKey`: `pk_live_<base64 of "clerk.example.com$">`.
pub fn clerk_frontend_api_url(publishable_key: &str) -> Option<String> {
    use base64::Engine;
    let encoded = publishable_key.splitn(3, '_').nth(2)?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(encoded))
        .ok()?;
    let host = String::from_utf8(decoded).ok()?;
    let host = host.strip_suffix('$').unwrap_or(&host);
    if host.is_empty() || host.contains('/') {
        return None;
    }
    let url = format!("https://{host}");
    url::Url::parse(&url).ok()?;
    Some(url)
}

fn hosted_app_origin(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    let loopback = url.scheme() == "http"
        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !loopback)
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

static CONFIG: LazyLock<Option<Config>> = LazyLock::new(|| {
    let relay_url = normalize_secure_relay_url(&value(
        "T3CODE_RELAY_URL",
        option_env!("T3CODE_RELAY_URL"),
    )?)?;
    let clerk_url = clerk_frontend_api_url(&value(
        "T3CODE_CLERK_PUBLISHABLE_KEY",
        option_env!("T3CODE_CLERK_PUBLISHABLE_KEY"),
    )?)?;
    let client_id = value(
        "T3CODE_CLERK_CLI_OAUTH_CLIENT_ID",
        option_env!("T3CODE_CLERK_CLI_OAUTH_CLIENT_ID"),
    )?;
    let hosted_app_url = hosted_app_origin(
        &value("T3CODE_HOSTED_APP_URL", option_env!("T3CODE_HOSTED_APP_URL"))
            .unwrap_or_else(|| "https://app.t3.codes".into()),
    )?;
    Some(Config {
        relay_url,
        clerk_url,
        client_id,
        hosted_app_url,
    })
});

/// T3 Connect's endpoints, or `None` in a build without them (no sign-in, no relay routes).
pub fn config() -> Option<&'static Config> {
    CONFIG.as_ref()
}

/// The signed-in cloud account, as the UI shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// Clerk's user id (`sub`), which scopes cached tokens.
    pub account_id: String,
    /// The email or username the sign-in named.
    pub label: Option<String>,
}

/// Everything T3 Connect keeps on this device, shared by the UI and the connection thread.
pub struct Connect {
    pub(crate) document: Mutex<store::Document>,
    path: Option<std::path::PathBuf>,
    key: OnceLock<Option<Arc<dpop::Key>>>,
    pub(crate) config: Option<Config>,
    /// Serializes Clerk refreshes, which can rotate the refresh token.
    pub(crate) refresh: tokio::sync::Mutex<()>,
    /// Serializes environment token mints per process, as `tokenLock` does.
    pub(crate) mint: tokio::sync::Mutex<()>,
    /// Pinged when the sign-in changes (signed in, signed out, refused for good).
    changes: (async_channel::Sender<()>, async_channel::Receiver<()>),
}

static GLOBAL: LazyLock<Arc<Connect>> = LazyLock::new(|| {
    // Tests never read or write this user's T3 Connect store.
    let path = if cfg!(test) { None } else { store::path() };
    Arc::new(Connect::new(
        path.as_deref().map(store::Document::load).unwrap_or_default(),
        path,
        config().cloned(),
    ))
});

impl Connect {
    pub fn new(document: store::Document, path: Option<std::path::PathBuf>, config: Option<Config>) -> Self {
        Self {
            document: Mutex::new(document),
            path,
            key: OnceLock::new(),
            config,
            refresh: tokio::sync::Mutex::new(()),
            mint: tokio::sync::Mutex::new(()),
            changes: async_channel::bounded(1),
        }
    }

    /// Tells whoever watches `changes` that the sign-in changed.
    pub fn notify(&self) {
        let _ = self.changes.0.try_send(());
    }

    /// Wakes once per batch of sign-in changes.
    pub fn changes(&self) -> async_channel::Receiver<()> {
        self.changes.1.clone()
    }

    /// This app's T3 Connect state, loaded once from disk.
    pub fn global() -> Arc<Connect> {
        GLOBAL.clone()
    }

    /// An in-memory instance for tests.
    #[cfg(test)]
    pub fn in_memory(config: Option<Config>) -> Arc<Connect> {
        Arc::new(Self::new(store::Document::default(), None, config))
    }

    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut store::Document) -> T) -> T {
        let mut document = self.document.lock().unwrap_or_else(|e| e.into_inner());
        let result = change(&mut document);
        if let Some(path) = &self.path {
            document.save(path);
        }
        result
    }

    pub(crate) fn read<T>(&self, read: impl FnOnce(&store::Document) -> T) -> T {
        read(&self.document.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// This device's DPoP key: loaded, or made and saved the first time. `None` only when the
    /// platform's randomness failed.
    pub fn key(&self) -> Option<Arc<dpop::Key>> {
        self.key
            .get_or_init(|| {
                let saved = self.read(|d| d.dpop_key.clone());
                if let Some(key) = saved.as_deref().and_then(dpop::Key::from_saved) {
                    return Some(Arc::new(key));
                }
                let (key, saved) = dpop::Key::generate()?;
                self.update(|d| d.dpop_key = Some(saved));
                Some(Arc::new(key))
            })
            .clone()
    }

    pub fn identity(&self) -> Option<Identity> {
        self.read(|d| {
            d.session.as_ref().map(|session| Identity {
                account_id: session.account_id.clone(),
                label: session.identity.clone(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_urls_must_be_bare_https_origins() {
        assert_eq!(normalize_secure_relay_url("https://relay.t3.codes/").as_deref(), Some("https://relay.t3.codes"));
        assert_eq!(normalize_secure_relay_url(" https://relay.t3.codes ").as_deref(), Some("https://relay.t3.codes"));
        assert!(normalize_secure_relay_url("http://relay.t3.codes").is_none());
        assert!(normalize_secure_relay_url("https://relay.t3.codes/v1").is_none());
        assert!(normalize_secure_relay_url("https://u:p@relay.t3.codes").is_none());
        assert!(normalize_secure_relay_url("https://relay.t3.codes/?a=1").is_none());
    }

    #[test]
    fn publishable_keys_name_their_frontend_api() {
        use base64::Engine;
        let key = format!(
            "pk_live_{}",
            base64::engine::general_purpose::STANDARD.encode("clerk.t3.codes$")
        );
        assert_eq!(clerk_frontend_api_url(&key).as_deref(), Some("https://clerk.t3.codes"));
        let path = format!(
            "pk_test_{}",
            base64::engine::general_purpose::STANDARD.encode("clerk.t3.codes/x$")
        );
        assert!(clerk_frontend_api_url(&path).is_none());
        assert!(clerk_frontend_api_url("pk_live_").is_none());
    }

    #[test]
    fn hosted_app_urls_are_https_or_loopback_origins() {
        assert_eq!(hosted_app_origin("https://app.t3.codes").as_deref(), Some("https://app.t3.codes"));
        assert_eq!(hosted_app_origin("http://localhost:5733/").as_deref(), Some("http://localhost:5733"));
        assert!(hosted_app_origin("http://app.t3.codes").is_none());
        assert!(hosted_app_origin("https://app.t3.codes/connect").is_none());
    }

    #[test]
    fn the_key_is_made_once_and_kept() {
        let connect = Connect::in_memory(None);
        let key = connect.key().unwrap();
        assert_eq!(connect.key().unwrap().thumbprint(), key.thumbprint());
        let saved = connect.read(|d| d.dpop_key.clone()).unwrap();
        assert_eq!(dpop::Key::from_saved(&saved).unwrap().thumbprint(), key.thumbprint());
    }
}
