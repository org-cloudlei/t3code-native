//! Environment sessions bound to this device's DPoP key (`authorization/service.ts`'s
//! `authorizeDpop`, `authorizeDirectDpop`, `renewDpopBeforeExpiry`, and
//! `resolveRemoteDpopWebSocketConnectionUrl` in `authorization/remote.ts`).
//!
//! Over T3 Connect the relay asks the environment to mint a one-time bootstrap credential bound
//! to this key, and this device spends it with the environment directly. The relay never sees
//! the session token, and the credential is useless without the key.

use super::store::{Endpoint, EnvironmentToken};
use super::{Connect, dpop, relay, session};
use crate::environment::{Failure, Hop, Reason, Via};
use crate::i18n::{t, t_with};
use serde_json::Value;
use std::time::Duration;

/// `DPOP_ACCESS_TOKEN_REFRESH_SKEW_MS`.
pub const REFRESH_SKEW_MS: i64 = 60_000;
const CACHED_ENDPOINT_SOCKET_TIMEOUT: Duration = Duration::from_secs(3);
const NEARBY_DESCRIPTOR_TIMEOUT: Duration = Duration::from_secs(3);

/// `environmentMismatchError`.
pub fn environment_mismatch(expected: &str, actual: &str) -> Failure {
    Failure::blocked(
        Reason::Configuration,
        t_with(
            "This address now runs a different T3 Code install ({actual}, not {expected}). Remove this connection and add it again.",
            &[("actual", actual), ("expected", expected)],
        ),
    )
}

/// `approvalPendingError`: the host has not approved this device's key yet.
pub fn approval_pending(host: &str, thumbprint: &str, trace_id: Option<String>) -> Failure {
    let code = dpop::verification_code(thumbprint);
    let mut failure = Failure::transient(
        Reason::ApprovalPending,
        t_with(
            "Approve this device on {host}. It shows code {verificationCode}.",
            &[("host", host), ("verificationCode", &code)],
        ),
    )
    .at(Hop::Server)
    .via(Via::Relay)
    .because("approval_pending");
    failure.verification_code = Some(code);
    failure.trace_id = trace_id;
    failure
}

/// `mapRemoteEnvironmentError` for a request over `via`: over T3 Connect the relay already
/// reached the host, so a request that never arrives was blocked between this device and the
/// tunnel.
pub fn over(failure: Failure, via: Via) -> Failure {
    let unreachable = matches!(failure.reason, Reason::Network | Reason::Timeout);
    let mut failure = failure.via(via);
    if via == Via::Relay && unreachable {
        failure.hop = Some(Hop::Tunnel);
        failure.detail = format!("{} {}", failure.detail, t(relay::NETWORK_BLOCKING_HINT));
    }
    failure
}

/// `mapRemoteDpopEnvironmentError`: an environment's HTTP refusal of a DPoP request.
pub fn dpop_failure(status: u16, body: &Value, via: Via) -> Failure {
    let field = |key: &str| body.get(key).and_then(Value::as_str);
    if status == 401 && field("reason") == Some("invalid_credential") {
        let dpop_reason = field("dpopFailureReason");
        let mut failure = Failure::blocked(
            Reason::Authentication,
            relay::dpop_failure_text(&t("The environment credential is invalid."), dpop_reason),
        )
        .at(Hop::Server)
        .via(via);
        failure.trace_id = field("traceId").map(str::to_owned);
        failure.http_status = Some(status);
        if dpop_reason == Some("time_window") {
            failure.cause = Some("clock_skew");
        }
        return failure;
    }
    let mut failure = Failure::from_status(status, body).via(via);
    if failure.reason == Reason::ApprovalPending {
        failure.cause = Some("approval_pending");
    }
    failure
}

async fn error_body(response: reqwest::Response) -> (u16, Value) {
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

/// `exchangeRemoteDpopAccessToken`: spends a bootstrap credential, or renews an access token,
/// at the environment's `/oauth/token` with a proof from this device's key.
pub async fn exchange_token(
    http: &reqwest::Client,
    key: &dpop::Key,
    http_base_url: &str,
    credential: &str,
    renewal: bool,
) -> Result<(String, i64), Result<(u16, Value), Failure>> {
    let url = crate::environment::pairing::endpoint_url(http_base_url, "/oauth/token");
    let proof = key.proof("POST", &url, None).ok_or(Err(Failure::blocked(
        Reason::Configuration,
        t("Could not create the environment authorization proof."),
    )))?;
    let subject_type = if renewal {
        "urn:ietf:params:oauth:token-type:access_token"
    } else {
        "urn:t3:params:oauth:token-type:environment-bootstrap"
    };
    let form = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
        ("subject_token", credential),
        ("subject_token_type", subject_type),
        ("requested_token_type", "urn:ietf:params:oauth:token-type:access_token"),
        ("client_label", crate::auth::CLIENT_LABEL),
        ("client_device_type", "desktop"),
        ("client_os", crate::auth::client_os()),
    ];
    let response = http
        .post(url)
        .header("dpop", proof)
        .form(&form)
        .timeout(crate::auth::REMOTE_REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|error| Err(Failure::from_request(&error)))?;
    if !response.status().is_success() {
        return Err(Ok(error_body(response).await));
    }
    let body: Value = response.json().await.map_err(|error| {
        Err(Failure::transient(Reason::RemoteUnavailable, format!("{error}")).at(Hop::Server))
    })?;
    let token = body
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or(Err(Failure::transient(
            Reason::RemoteUnavailable,
            "The environment sent no access token.",
        )
        .at(Hop::Server)))?;
    let expires_in = body.get("expires_in").and_then(Value::as_i64).unwrap_or(0);
    Ok((token.to_owned(), crate::auth::now_ms() as i64 + expires_in * 1_000))
}

/// `resolveRemoteDpopWebSocketConnectionUrl`: a key-bound RPC ticket, then the socket URL with
/// an upgrade proof in its `dpop` parameter (a WebSocket cannot set headers).
pub async fn socket_url(
    http: &reqwest::Client,
    key: &dpop::Key,
    http_base_url: &str,
    ws_base_url: &str,
    access_token: &str,
    via: Via,
    timeout: Option<Duration>,
) -> Result<String, Failure> {
    let mut ticket = None;
    for path in ["/api/auth/websocket-ticket/rpc", "/api/auth/websocket-ticket"] {
        let url = crate::environment::pairing::endpoint_url(http_base_url, path);
        let proof = key.proof("POST", &url, Some(access_token)).ok_or_else(|| {
            Failure::blocked(Reason::Configuration, t("Could not create the websocket authorization proof."))
        })?;
        let response = http
            .post(url)
            .header("authorization", format!("DPoP {access_token}"))
            .header("dpop", proof)
            .timeout(timeout.unwrap_or(crate::auth::REMOTE_REQUEST_TIMEOUT))
            .send()
            .await
            .map_err(|error| over(Failure::from_request(&error), via))?;
        // A server that predates ticket audiences has no `/:use` route.
        if response.status().as_u16() == 404 && ticket.is_none() && path.ends_with("/rpc") {
            continue;
        }
        if !response.status().is_success() {
            let (status, body) = error_body(response).await;
            return Err(dpop_failure(status, &body, via));
        }
        let body: Value = response.json().await.unwrap_or(Value::Null);
        ticket = body.get("ticket").and_then(Value::as_str).map(str::to_owned);
        break;
    }
    let ticket = ticket.ok_or_else(|| {
        Failure::blocked(Reason::Configuration, t("The environment endpoint could not be found.")).at(Hop::Server)
    })?;
    let socket = crate::environment::pairing::rpc_socket_base(ws_base_url);
    let parsed = url::Url::parse(&socket)
        .map_err(|_| Failure::blocked(Reason::Configuration, t("The environment URL is invalid.")))?;
    let scheme = if parsed.scheme() == "wss" { "https" } else { "http" };
    let host = parsed.host_str().unwrap_or_default();
    let host = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let upgrade = key
        .proof("GET", &format!("{scheme}://{host}{}", parsed.path()), Some(&ticket))
        .ok_or_else(|| {
            Failure::blocked(Reason::Configuration, t("Could not create the websocket authorization proof."))
        })?;
    let method = if via == Via::Relay { "relay" } else { "direct" };
    Ok(crate::auth::socket_url_with(ws_base_url, &ticket, method, &[("dpop", &upgrade)]))
}

/// An environment session over T3 Connect, ready to open.
#[derive(Clone, Debug)]
pub struct Authorized {
    pub http_base_url: String,
    pub ws_base_url: String,
    pub socket_url: String,
    pub access_token: String,
    pub expires_at_epoch_ms: i64,
    pub descriptor: Value,
}

async fn descriptor(http: &reqwest::Client, base: &str, via: Via, environment_id: &str) -> Result<Value, Failure> {
    let timeout = if via == Via::Direct && crate::environment::routes::is_nearby_address(base) {
        NEARBY_DESCRIPTOR_TIMEOUT
    } else {
        crate::auth::REMOTE_REQUEST_TIMEOUT
    };
    let descriptor = crate::auth::descriptor(http, base, timeout)
        .await
        .map_err(|failure| over(failure, via))?;
    let actual = descriptor.get("environmentId").and_then(Value::as_str).unwrap_or_default();
    if actual != environment_id {
        return Err(environment_mismatch(environment_id, actual));
    }
    Ok(descriptor)
}

/// `exchangeDpopToken`: the relay's bootstrap credential, spent with the environment.
async fn mint(
    connect: &Connect,
    http: &reqwest::Client,
    key: &dpop::Key,
    environment_id: &str,
) -> Result<(EnvironmentToken, Value), Failure> {
    let config = connect.config.clone().ok_or_else(session::signed_out)?;
    let (clerk_token, account_id) = session::clerk_token(connect, http).await?;
    let client = relay::Relay {
        connect,
        http,
        relay_url: &config.relay_url,
    };
    let (endpoint, credential) = client
        .connect_environment(&clerk_token, &account_id, environment_id)
        .await?;
    let described = descriptor(http, &endpoint.http_base_url, Via::Relay, environment_id).await?;
    let label = described
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or(environment_id)
        .to_owned();
    if connect.identity().is_none_or(|identity| identity.account_id != account_id) {
        return Err(Failure::blocked(
            Reason::Authentication,
            t("Your cloud sign-in changed. Sign in again to authorize the environment."),
        ));
    }
    let (access_token, expires_at_epoch_ms) =
        match exchange_token(http, key, &endpoint.http_base_url, &credential, false).await {
            Ok(token) => token,
            Err(Ok((403, body))) if body.get("code").and_then(Value::as_str) == Some("connect_approval_pending") => {
                let trace = body.get("traceId").and_then(Value::as_str).map(str::to_owned);
                return Err(approval_pending(&label, key.thumbprint(), trace));
            }
            Err(Ok((status, body))) => return Err(dpop_failure(status, &body, Via::Relay)),
            Err(Err(failure)) => return Err(over(failure, Via::Relay)),
        };
    Ok((
        EnvironmentToken {
            environment_id: environment_id.to_owned(),
            account_id,
            label,
            endpoint,
            access_token,
            expires_at_epoch_ms,
            dpop_thumbprint: key.thumbprint().to_owned(),
        },
        described,
    ))
}

/// `getDpopToken`: the cached session for this account and key while it has a minute left,
/// else a new one. `rejected` is a token the host just refused.
pub async fn environment_token(
    connect: &Connect,
    http: &reqwest::Client,
    environment_id: &str,
    rejected: Option<&str>,
) -> Result<(EnvironmentToken, Option<Value>), Failure> {
    let identity = connect.identity().ok_or_else(session::signed_out)?;
    let key = connect.key().ok_or_else(|| {
        Failure::blocked(Reason::Configuration, t("Could not load the environment authorization key."))
    })?;
    let _guard = connect.mint.lock().await;
    let now = crate::auth::now_ms() as i64;
    let cached = connect.read(|d| d.environment_token(environment_id).cloned());
    if let Some(token) = cached {
        if token.account_id == identity.account_id
            && token.dpop_thumbprint == key.thumbprint()
            && token.expires_at_epoch_ms > now + REFRESH_SKEW_MS
            && Some(token.access_token.as_str()) != rejected
        {
            return Ok((token, None));
        }
        if let Some(rejected) = rejected {
            connect.update(|d| d.remove_environment_token(environment_id, rejected));
        }
    }
    let (token, descriptor) = mint(connect, http, &key, environment_id).await?;
    connect.update(|d| d.put_environment_token(token.clone()));
    Ok((token, Some(descriptor)))
}

/// `authorizeDpop`: a T3 Connect session for `environment_id`, over the relay's tunnel or over
/// `direct` (a learned address the same token works on, since each proof names its URL).
pub async fn authorize(
    connect: &Connect,
    http: &reqwest::Client,
    environment_id: &str,
    direct: Option<&Endpoint>,
) -> Result<Authorized, Failure> {
    let direct_descriptor = match direct {
        Some(endpoint) => Some(descriptor(http, &endpoint.http_base_url, Via::Direct, environment_id).await?),
        None => None,
    };
    let key = connect.key().ok_or_else(|| {
        Failure::blocked(Reason::Configuration, t("Could not load the environment authorization key."))
    })?;
    let open = |token: EnvironmentToken, minted: Option<Value>, timeout: Option<Duration>| {
        open_session(
            http,
            key.clone(),
            environment_id,
            direct.cloned(),
            direct_descriptor.clone(),
            token,
            minted,
            timeout,
        )
    };
    // Only a failure made on this device (a proof) stops before a fresh token is tried.
    let local = |failure: &Failure| failure.blocked && failure.hop.is_none() && failure.http_status.is_none();
    let (mut token, mut minted) = environment_token(connect, http, environment_id, None).await?;
    if minted.is_none() {
        match open(token.clone(), None, Some(CACHED_ENDPOINT_SOCKET_TIMEOUT)).await {
            Ok(authorized) => return Ok(authorized),
            Err(failure) if local(&failure) => return Err(failure),
            // An unreachable direct address says nothing about the token, so keep it for the
            // T3 Connect route rather than forcing a relay round trip.
            Err(failure) if direct.is_some() && failure.http_status != Some(401) => return Err(failure),
            Err(_) => {}
        }
        (token, minted) = environment_token(connect, http, environment_id, Some(&token.access_token)).await?;
    }
    match open(token.clone(), minted, None).await {
        Ok(authorized) => Ok(authorized),
        Err(failure) => {
            if direct.is_none() || local(&failure) {
                connect.update(|d| d.remove_environment_token(environment_id, &token.access_token));
            }
            Err(failure)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn open_session(
    http: &reqwest::Client,
    key: std::sync::Arc<dpop::Key>,
    environment_id: &str,
    direct: Option<Endpoint>,
    direct_descriptor: Option<Value>,
    token: EnvironmentToken,
    minted: Option<Value>,
    timeout: Option<Duration>,
) -> Result<Authorized, Failure> {
    let via = if direct.is_some() { Via::Direct } else { Via::Relay };
    let endpoint = direct.unwrap_or_else(|| token.endpoint.clone());
    let url = socket_url(
        http,
        &key,
        &endpoint.http_base_url,
        &endpoint.ws_base_url,
        &token.access_token,
        via,
        timeout,
    )
    .await?;
    // A cached token comes without a descriptor; that read needs no ticket.
    let described = match direct_descriptor.or(minted) {
        Some(described) => described,
        None => descriptor(http, &token.endpoint.http_base_url, Via::Relay, environment_id).await?,
    };
    Ok(Authorized {
        http_base_url: endpoint.http_base_url,
        ws_base_url: endpoint.ws_base_url,
        socket_url: url,
        access_token: token.access_token,
        expires_at_epoch_ms: token.expires_at_epoch_ms,
        descriptor: described,
    })
}

/// `directDpopToken`: a direct address's key-bound credential, renewed with the host itself
/// once it is within a minute of expiry.
pub async fn renew_direct(
    http: &reqwest::Client,
    key: &dpop::Key,
    http_base_url: &str,
    access_token: &str,
) -> Result<(String, i64), Failure> {
    match exchange_token(http, key, http_base_url, access_token, true).await {
        Ok(token) => Ok(token),
        Err(Ok((status, body))) => Err(dpop_failure(status, &body, Via::Direct)),
        Err(Err(failure)) => Err(failure.via(Via::Direct)),
    }
}

/// The headers that authorize one HTTP request with a DPoP token.
pub fn request_headers(key: &dpop::Key, method: &str, url: &str, access_token: &str) -> Vec<(&'static str, String)> {
    let mut headers = vec![("authorization", format!("DPoP {access_token}"))];
    if let Some(proof) = key.proof(method, url, Some(access_token)) {
        headers.push(("dpop", proof));
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_pending_shows_the_devices_code() {
        let failure = approval_pending("Mac mini", "AAAAAAAAzz", Some("trace".into()));
        assert_eq!(failure.detail, "Approve this device on Mac mini. It shows code 2222-2222.");
        assert_eq!(failure.verification_code.as_deref(), Some("2222-2222"));
        assert!(!failure.blocked);
        assert_eq!(failure.cause, Some("approval_pending"));
    }

    #[test]
    fn dpop_refusals_carry_the_clock_hint() {
        let skew = dpop_failure(
            401,
            &serde_json::json!({"code": "auth_invalid", "reason": "invalid_credential", "dpopFailureReason": "time_window", "traceId": "t"}),
            Via::Relay,
        );
        assert!(skew.blocked);
        assert_eq!(skew.cause, Some("clock_skew"));
        assert!(skew.detail.ends_with(relay::DPOP_CLOCK_HINT));
        assert!(!skew.is_host_credential_refusal());
        let invalid = dpop_failure(401, &serde_json::json!({"reason": "invalid_credential", "traceId": "t"}), Via::Direct);
        assert!(invalid.is_host_credential_refusal());
        let pending = dpop_failure(403, &serde_json::json!({"code": "connect_approval_pending", "traceId": "t"}), Via::Relay);
        assert_eq!(pending.reason, Reason::ApprovalPending);
    }

    #[test]
    fn requests_that_never_arrive_over_t3_connect_blame_the_tunnel() {
        let failure = over(Failure::transient(Reason::Network, "Failed to fetch").at(Hop::Server), Via::Relay);
        assert_eq!(failure.hop, Some(Hop::Tunnel));
        assert!(failure.detail.ends_with(relay::NETWORK_BLOCKING_HINT));
        let direct = over(Failure::transient(Reason::Network, "x").at(Hop::Server), Via::Direct);
        assert_eq!(direct.hop, Some(Hop::Server));
    }
}
