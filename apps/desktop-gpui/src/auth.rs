//! Desktop bootstrap auth, mirroring `apps/desktop/src/backend/DesktopLocalEnvironmentAuth.ts`
//! and `packages/client-runtime/src/authorization/remote.ts`: the primary's bootstrap exchange,
//! pairing a remote environment, and the socket tickets both use.

use crate::environment::pairing::{endpoint_url, rpc_socket_base};
use crate::environment::{Failure, Hop, Reason};
use anyhow::{Result, bail};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BOOTSTRAP_WINDOW_MS: u128 = 43_200_000;

fn hmac_hex(secret: &str, message: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key");
    mac.update(message.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// `packages/shared/src/desktopBootstrapToken.ts`: HMAC over a 12-hour window.
pub fn bootstrap_token(secret: &str, now_ms: u128) -> String {
    hmac_hex(
        secret,
        &format!("t3-desktop-bootstrap:{}", now_ms / BOOTSTRAP_WINDOW_MS),
    )
}

/// `packages/shared/src/desktopReadinessProof.ts`: proves a listener is the launch we started.
pub fn readiness_proof(secret: &str, challenge: &str) -> String {
    hmac_hex(secret, &format!("t3-desktop-readiness:{challenge}"))
}

pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[derive(Deserialize)]
struct AccessToken {
    access_token: String,
}

#[derive(Deserialize)]
struct Ticket {
    ticket: String,
}

/// Exchanges the bootstrap secret for a bearer token, retrying while the server warms up.
pub async fn access_token(http: &reqwest::Client, base: &str, secret: &str) -> Result<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let form = [
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("subject_token", &bootstrap_token(secret, now_ms())),
            (
                "subject_token_type",
                "urn:t3:params:oauth:token-type:environment-bootstrap",
            ),
            (
                "requested_token_type",
                "urn:ietf:params:oauth:token-type:access_token",
            ),
            ("client_label", CLIENT_LABEL),
            ("client_device_type", "desktop"),
            ("client_os", client_os()),
        ];
        let result = http
            .post(format!("{base}/oauth/token"))
            .form(&form)
            .send()
            .await;
        let retryable = match result {
            Ok(res) if res.status().is_success() => {
                return Ok(res.json::<AccessToken>().await?.access_token);
            }
            Ok(res) => {
                let status = res.status().as_u16();
                if !matches!(status, 502..=504) {
                    bail!(
                        "token exchange failed: {status} {}",
                        res.text().await.unwrap_or_default()
                    );
                }
                true
            }
            Err(_) => true,
        };
        if !retryable || tokio::time::Instant::now() > deadline {
            bail!("token exchange timed out");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// `clientOsFromElectronPlatform`: the names the server shows in Sharing & access.
pub fn client_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        _ => "other",
    }
}

/// `clientPresentationMetadata`'s desktop label, stored on the server with each session.
pub const CLIENT_LABEL: &str = "T3 Code Desktop";

/// `DEFAULT_REMOTE_REQUEST_TIMEOUT_MS`.
pub const REMOTE_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

async fn error_body(response: reqwest::Response) -> (u16, serde_json::Value) {
    let status = response.status().as_u16();
    let body = response.json().await.unwrap_or(serde_json::Value::Null);
    (status, body)
}

/// `fetchRemoteEnvironmentDescriptor`: who answers at `base`. Nothing secret is sent.
pub async fn descriptor(
    http: &reqwest::Client,
    base: &str,
    timeout: Duration,
) -> Result<serde_json::Value, Failure> {
    let response = http
        .get(endpoint_url(base, "/.well-known/t3/environment"))
        .timeout(timeout)
        .send()
        .await
        .map_err(|error| Failure::from_request(&error))?;
    if !response.status().is_success() {
        let (status, body) = error_body(response).await;
        return Err(Failure::from_status(status, &body));
    }
    let descriptor: serde_json::Value = response.json().await.map_err(|error| {
        Failure::transient(Reason::RemoteUnavailable, format!("{error}")).at(Hop::Server)
    })?;
    if descriptor
        .get("environmentId")
        .and_then(serde_json::Value::as_str)
        .is_none()
    {
        return Err(Failure::transient(
            Reason::RemoteUnavailable,
            "The server did not describe itself as a T3 Code environment.",
        )
        .at(Hop::Server));
    }
    Ok(descriptor)
}

/// `bootstrapRemoteBearerSession`: spends a one-time pairing code for a bearer session.
pub async fn pair(http: &reqwest::Client, base: &str, credential: &str) -> Result<String, Failure> {
    let form = [
        (
            "grant_type",
            "urn:ietf:params:oauth:grant-type:token-exchange",
        ),
        ("subject_token", credential),
        (
            "subject_token_type",
            "urn:t3:params:oauth:token-type:environment-bootstrap",
        ),
        (
            "requested_token_type",
            "urn:ietf:params:oauth:token-type:access_token",
        ),
        ("client_label", CLIENT_LABEL),
        ("client_device_type", "desktop"),
        ("client_os", client_os()),
    ];
    let response = http
        .post(endpoint_url(base, "/oauth/token"))
        .form(&form)
        .timeout(REMOTE_REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|error| Failure::from_request(&error))?;
    if !response.status().is_success() {
        let (status, body) = error_body(response).await;
        let mut failure = Failure::from_status(status, &body);
        // `auth_invalid` here means the pairing code, not a saved credential.
        if status == 401 {
            failure.detail = "The pairing code is invalid or has expired.".into();
        }
        return Err(failure);
    }
    response
        .json::<AccessToken>()
        .await
        .map(|token| token.access_token)
        .map_err(|error| {
            Failure::transient(Reason::RemoteUnavailable, format!("{error}")).at(Hop::Server)
        })
}

/// `issueRemoteWebSocketTicket`: the RPC-bound ticket, or the bare one an older server issues.
pub async fn websocket_ticket(
    http: &reqwest::Client,
    base: &str,
    token: &str,
) -> Result<String, Failure> {
    for path in [
        "/api/auth/websocket-ticket/rpc",
        "/api/auth/websocket-ticket",
    ] {
        let response = http
            .post(endpoint_url(base, path))
            .bearer_auth(token)
            .timeout(REMOTE_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|error| Failure::from_request(&error))?;
        if response.status().as_u16() == 404 {
            continue;
        }
        if !response.status().is_success() {
            let (status, body) = error_body(response).await;
            return Err(Failure::from_status(status, &body));
        }
        return response
            .json::<Ticket>()
            .await
            .map(|ticket| ticket.ticket)
            .map_err(|error| {
                Failure::transient(Reason::RemoteUnavailable, format!("{error}")).at(Hop::Server)
            });
    }
    Err(Failure::blocked(
        Reason::Configuration,
        crate::i18n::t("The environment endpoint could not be found."),
    )
    .at(Hop::Server))
}

/// The RPC socket URL with its ticket, this client's presentation and how it got there
/// (`resolveRemoteWebSocketConnectionUrl`).
pub fn socket_url_via(base_ws: &str, ticket: &str, method: &str) -> String {
    socket_url_with(base_ws, ticket, method, &[])
}

/// `socket_url_via` with more parameters, such as a DPoP upgrade proof.
pub fn socket_url_with(base_ws: &str, ticket: &str, method: &str, extra: &[(&str, &str)]) -> String {
    let params = [
        ("wsTicket", ticket),
        ("clientSurface", "desktop"),
        ("clientAppVersion", env!("T3_APP_VERSION")),
        ("clientDeviceType", "desktop"),
        ("clientOs", client_os()),
        ("connectionMethod", method),
        ("orchestrationProtocol", "2"),
        (
            "clientCapabilities",
            "settingsSecretReferences,httpUsageLimitSources",
        ),
        ("frameParts", "1"),
    ];
    let query: Vec<String> = params
        .iter()
        .chain(extra)
        .map(|(k, v)| format!("{k}={}", encode_component(v)))
        .collect();
    format!("{}?{}", rpc_socket_base(base_ws), query.join("&"))
}

fn encode_component(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_stable_within_a_window_and_changes_across() {
        let a = bootstrap_token("secret", 0);
        assert_eq!(a, bootstrap_token("secret", BOOTSTRAP_WINDOW_MS - 1));
        assert_ne!(a, bootstrap_token("secret", BOOTSTRAP_WINDOW_MS));
        assert_eq!(a.len(), 64);
    }

    #[test]
    fn socket_url_carries_protocol_and_escapes_values() {
        let url = socket_url_via("ws://127.0.0.1:3773", "a b/c", "direct");
        assert!(url.starts_with("ws://127.0.0.1:3773/ws?wsTicket=a%20b%2Fc&"));
        assert!(url.contains("orchestrationProtocol=2"));
        assert!(url.contains("frameParts=1"));
    }
}
