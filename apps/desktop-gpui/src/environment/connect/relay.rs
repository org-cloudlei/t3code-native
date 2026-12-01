//! The relay's client API (`relay/managedRelay.ts`, `RelayApi` in `contracts/relay.ts`) and how
//! its failures read as connection failures (`mapManagedRelayError` in `connection/errors.ts`,
//! `relay/errorPresentation.ts`).

use super::Connect;
use super::store::RelayToken;
use crate::environment::{Failure, Hop, Reason, Via};
use crate::i18n::{number, t, t_with};
use serde_json::{Value, json};
use std::time::Duration;

/// `MANAGED_RELAY_REQUEST_TIMEOUT_MS`.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// `RelayWebClientId`: desktop and web share the relay's public web client.
pub const CLIENT_ID: &str = "t3-web";
pub const CONNECT_SCOPE: &str = "environment:connect";
pub const STATUS_SCOPE: &str = "environment:status";

pub const NETWORK_BLOCKING_HINT: &str = "Your DNS or firewall may be blocking T3 Connect. Try another network, such as a different Wi-Fi or mobile data.";
pub const DPOP_CLOCK_HINT: &str =
    "Hint: Check that automatic date and time is enabled on both devices, then try again.";
pub const DPOP_UNKNOWN_HINT: &str = "Hint: Try again. If it still fails, clock skew may be the cause; check that automatic date and time is enabled on both devices.";
pub const DPOP_RETRY_HINT: &str = "Hint: Try again. If the problem continues, copy the trace ID.";

/// `dpopFailureText`.
pub fn dpop_failure_text(message: &str, reason: Option<&str>) -> String {
    let hint = t(match reason {
        Some("time_window") => DPOP_CLOCK_HINT,
        None => DPOP_UNKNOWN_HINT,
        Some(_) => DPOP_RETRY_HINT,
    });
    format!("{message} {hint}")
}

/// A relay request that did not succeed.
#[derive(Clone, Debug, PartialEq)]
pub enum RelayError {
    /// The request never reached the relay.
    Transport(String),
    Timeout,
    /// The relay answered with an error status; `body` holds its tagged error when it sent one.
    Status {
        status: u16,
        body: Value,
        trace_id: Option<String>,
    },
    /// Something on this device: the DPoP key, a proof, or an unexpected answer.
    Device(String),
    /// The relay granted scopes other than the ones asked for.
    UnexpectedScopes,
}

impl RelayError {
    #[cfg(test)]
    pub fn transport(message: &str) -> Self {
        RelayError::Transport(message.to_owned())
    }

    pub fn from_body(status: Option<u16>, body: &Value, traceparent: Option<&str>) -> Self {
        RelayError::Status {
            status: status.unwrap_or(500),
            body: body.clone(),
            trace_id: traceparent.and_then(traceparent_trace_id),
        }
    }

    fn relay_error(&self) -> Option<&Value> {
        match self {
            RelayError::Status { body, .. } if body.get("_tag").and_then(Value::as_str).is_some() => Some(body),
            _ => None,
        }
    }

    /// `isRejectedDpopAccessToken`: the relay no longer takes a cached DPoP token.
    fn rejected_access_token(&self) -> bool {
        self.relay_error().is_some_and(|body| {
            tag(body) == "RelayAuthInvalidError" && field(body, "reason") == Some("invalid_bearer")
        })
    }
}

/// `TRACEPARENT_TRACE_ID`.
fn traceparent_trace_id(value: &str) -> Option<String> {
    let parts: Vec<&str> = value.split('-').collect();
    (parts.len() == 4 && parts[1].len() == 32 && parts[1].bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| parts[1].to_owned())
}

fn tag(body: &Value) -> &str {
    body.get("_tag").and_then(Value::as_str).unwrap_or_default()
}

fn field<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.get(key).and_then(Value::as_str)
}

/// `relayProtectedErrorText`.
fn protected_text(body: &Value) -> String {
    let reason = field(body, "reason").unwrap_or_default();
    match tag(body) {
        "RelayAuthInvalidError" => match reason {
            "invalid_dpop" => {
                dpop_failure_text(&t("Relay rejected the DPoP proof."), field(body, "dpopFailureReason"))
            }
            "not_authorized" => t("Relay rejected the authenticated request."),
            _ => t("Relay rejected the cloud session token."),
        },
        "RelayEnvironmentLinkProofExpiredError" => t("Relay rejected an expired environment link proof."),
        "RelayEnvironmentLinkProofInvalidError" => {
            t_with("Relay rejected the environment link proof ({reason}).", &[("reason", reason)])
        }
        "RelayEnvironmentConnectNotAuthorizedError" => match reason {
            "environment_link_not_found" => t("Relay has no active link for this environment. If it was deregistered from T3 Connect, link it again on that machine."),
            "managed_endpoint_allocation_not_ready" => {
                t("The environment's T3 Connect tunnel is still being set up.")
            }
            "endpoint_provider_not_managed" => t("This environment is linked only to publish agent activity, so it cannot accept connections. On that computer, open Settings > Sharing & access and turn T3 Connect on."),
            "" => t("Relay rejected the environment connection request."),
            reason => t_with("Relay rejected the environment connection request ({reason}).", &[("reason", reason)]),
        },
        "RelayEnvironmentEndpointUnavailableError" => {
            t_with("Relay could not reach the environment endpoint ({reason}).", &[("reason", reason)])
        }
        "RelayEnvironmentEndpointTimedOutError" => t("Relay timed out while contacting the environment endpoint."),
        "RelayEnvironmentLinkFailedError" => {
            t_with("Relay could not link the environment ({reason}).", &[("reason", reason)])
        }
        "RelayEnvironmentLinkUnavailableError" => match field(body, "provisioningStage") {
            Some(stage) => t_with(
                "Relay cannot provision the managed endpoint ({reason}). Failed stage: {stage}.",
                &[("reason", reason), ("stage", stage)],
            ),
            None => t_with("Relay cannot provision the managed endpoint ({reason}).", &[("reason", reason)]),
        },
        "RelayEnvironmentLinkLimitExceededError" => {
            let max = body.get("maxTunnels").and_then(Value::as_u64).unwrap_or(0);
            let max_tunnels = ("maxTunnels", number(max));
            if max < 10 {
                t_with(
                    "Relay refused the link: this account already has its maximum of {maxTunnels} managed tunnels. Unlink an environment, or link a paid T3 Chat account in your T3 Connect account settings on web or desktop. Pro raises the default limit to {pro} and Premier to {premier}.",
                    &[(max_tunnels.0, &max_tunnels.1), ("pro", &number(3)), ("premier", &number(10))],
                )
            } else {
                t_with(
                    "Relay refused the link: this account already has its maximum of {maxTunnels} managed tunnels. Unlink an environment to free one up.",
                    &[(max_tunnels.0, &max_tunnels.1)],
                )
            }
        }
        "RelayInternalError" => t_with("Relay encountered an internal error ({reason}).", &[("reason", reason)]),
        other => format!("Relay returned {other}."),
    }
}

/// `REQUEST_FAILED_TEXT` for an action: its sentence alone, and the one a detail follows.
fn failed_text(action: &str) -> (String, String) {
    match action {
        "exchange relay DPoP access token" => (
            t("Could not exchange relay DPoP access token."),
            t("Could not exchange relay DPoP access token:"),
        ),
        "list relay-managed environments" => (
            t("Could not list relay-managed environments."),
            t("Could not list relay-managed environments:"),
        ),
        "get relay environment status" => (
            t("Could not get relay environment status."),
            t("Could not get relay environment status:"),
        ),
        "connect relay environment" => (
            t("Could not connect relay environment."),
            t("Could not connect relay environment:"),
        ),
        action => (format!("Could not {action}."), format!("Could not {action}:")),
    }
}

/// `ManagedRelayRequestFailedError.message`: what a relay call that failed says.
pub fn error_message(error: &RelayError, action: &str) -> String {
    match error {
        RelayError::Transport(_) => format!("{} {}", failed_text(action).0, t(NETWORK_BLOCKING_HINT)),
        RelayError::Timeout => format!("{} {}", timeout_text(action), t(NETWORK_BLOCKING_HINT)),
        RelayError::Status { status, .. } => {
            let detail = match error.relay_error() {
                Some(body) => protected_text(body),
                None if *status == 504 => t("Relay timed out before it finished the request (HTTP 504). Try again in a few minutes. If it keeps failing, copy the trace ID when you report it."),
                None => t_with("Relay returned an unexpected HTTP {status}.", &[("status", &number(status))]),
            };
            format!("{} {detail}", failed_text(action).1)
        }
        RelayError::Device(message) => message.clone(),
        RelayError::UnexpectedScopes => t("Relay granted unexpected DPoP access token scopes."),
    }
}

/// `REQUEST_TIMED_OUT_TEXT`.
fn timeout_text(action: &str) -> String {
    match action {
        "exchange relay DPoP access token" => t("Relay DPoP access token exchange timed out."),
        "list relay-managed environments" => t("Relay environment listing timed out."),
        "get relay environment status" => t("Relay environment status request timed out."),
        "connect relay environment" => t("Relay environment connection timed out."),
        _ => "Relay request timed out.".into(),
    }
}

/// `mapManagedRelayError`.
pub fn map_relay_error(error: &RelayError, action: &str) -> Failure {
    let with = |mut failure: Failure, trace: Option<&str>| {
        failure.trace_id = trace.map(str::to_owned);
        failure
    };
    match error {
        RelayError::Status { status, trace_id, .. } => {
            let Some(body) = error.relay_error() else {
                // A status means the relay answered, so this device did reach it.
                let mut failure = Failure::transient(Reason::RelayUnavailable, error_message(error, action))
                    .at(Hop::Relay)
                    .because("relay_error");
                failure.http_status = Some(*status);
                return with(failure, trace_id.as_deref());
            };
            let detail = protected_text(body);
            let trace = field(body, "traceId");
            let reason = field(body, "reason").unwrap_or_default();
            let failure = match tag(body) {
                "RelayAuthInvalidError" => {
                    let failure = Failure::blocked(Reason::Authentication, detail).at(Hop::Relay);
                    if field(body, "dpopFailureReason") == Some("time_window") {
                        failure.because("clock_skew")
                    } else {
                        failure
                    }
                }
                "RelayEnvironmentLinkProofExpiredError"
                | "RelayAgentActivityPublishProofExpiredError"
                | "RelayAgentActivityPublishProofInvalidError" => {
                    Failure::blocked(Reason::Authentication, detail).at(Hop::Relay)
                }
                "RelayEnvironmentConnectNotAuthorizedError" => match reason {
                    // A host swapping in a new tunnel leaves its allocation unready until the
                    // tunnel is up, and nothing on the client changes when it is.
                    "managed_endpoint_allocation_not_ready" => {
                        Failure::transient(Reason::EndpointUnavailable, detail)
                            .at(Hop::Tunnel)
                            .because("tunnel_pending")
                    }
                    "endpoint_provider_not_managed" => Failure::blocked(Reason::Permission, detail)
                        .at(Hop::Tunnel)
                        .because("tunnel_not_enabled"),
                    "environment_link_not_found" => Failure::blocked(Reason::Permission, detail)
                        .at(Hop::Relay)
                        .because("not_linked"),
                    _ => Failure::blocked(Reason::Permission, detail).at(Hop::Relay),
                },
                "RelayEnvironmentLinkProofInvalidError" | "RelayEnvironmentLinkLimitExceededError" => {
                    Failure::blocked(Reason::Permission, detail).at(Hop::Relay)
                }
                "RelayEnvironmentEndpointTimedOutError" => Failure::transient(Reason::Timeout, detail)
                    .at(Hop::Tunnel)
                    .because("timeout"),
                "RelayEnvironmentEndpointUnavailableError" => {
                    let endpoint_failure = field(body, "endpointFailure").or(
                        (reason == "endpoint_response_invalid").then_some("invalid_response"),
                    );
                    // The tunnel carried the request when T3 Code is what failed to answer.
                    let hop = match endpoint_failure {
                        Some("origin_unreachable" | "invalid_response") => Hop::Server,
                        _ => Hop::Tunnel,
                    };
                    let mut failure = Failure::transient(Reason::EndpointUnavailable, detail)
                        .at(hop)
                        .via(Via::Relay);
                    failure.cause = endpoint_failure.and_then(endpoint_failure_cause);
                    failure.http_status = body
                        .get("endpointStatus")
                        .and_then(Value::as_u64)
                        .map(|s| s as u16);
                    failure
                }
                "RelayEnvironmentLinkUnavailableError" => {
                    Failure::transient(Reason::EndpointUnavailable, detail).at(Hop::Tunnel)
                }
                _ => Failure::transient(Reason::RelayUnavailable, detail)
                    .at(Hop::Relay)
                    .because("relay_error"),
            };
            with(failure, trace)
        }
        RelayError::Transport(_) => {
            Failure::transient(Reason::RelayUnavailable, error_message(error, action)).at(Hop::Relay)
        }
        RelayError::Timeout => Failure::transient(Reason::Timeout, error_message(error, action)).at(Hop::Relay),
        RelayError::Device(message) => Failure::blocked(Reason::Authentication, message.clone()).at(Hop::Device),
        RelayError::UnexpectedScopes => {
            Failure::blocked(Reason::Permission, error_message(error, action)).at(Hop::Relay)
        }
    }
}

/// The `RelayEnvironmentEndpointFailure` literals, as the failure's cause.
pub fn endpoint_failure_cause(value: &str) -> Option<&'static str> {
    [
        "tunnel_down",
        "origin_unreachable",
        "dns",
        "tls",
        "refused",
        "timeout",
        "invalid_response",
        "unknown",
    ]
    .into_iter()
    .find(|cause| *cause == value)
}

/// `encodeOAuthScope` / `oauthScopeSetEquals`.
fn scope_set_equals(value: &str, expected: &[&str]) -> bool {
    let granted: Vec<&str> = value.split(' ').filter(|s| !s.is_empty()).collect();
    granted.len() == expected.len() && granted.iter().all(|scope| expected.contains(scope))
}

async fn send(request: reqwest::RequestBuilder) -> Result<Value, RelayError> {
    let response = request.timeout(REQUEST_TIMEOUT).send().await.map_err(|error| {
        if error.is_timeout() {
            RelayError::Timeout
        } else {
            RelayError::Transport(format!("{error}"))
        }
    })?;
    let status = response.status().as_u16();
    let traceparent = response
        .headers()
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(RelayError::from_body(Some(status), &body, traceparent.as_deref()))
    }
}

/// `RelayClientEnvironmentRecord`.
#[derive(Clone, Debug, PartialEq)]
pub struct RelayEnvironment {
    pub environment_id: String,
    pub label: String,
    pub http_base_url: String,
    pub ws_base_url: String,
    pub provider_kind: String,
    pub linked_at: String,
}

impl RelayEnvironment {
    fn parse(value: &Value) -> Option<Self> {
        let endpoint = value.get("endpoint")?;
        Some(Self {
            environment_id: field(value, "environmentId")?.to_owned(),
            label: field(value, "label")?.to_owned(),
            http_base_url: field(endpoint, "httpBaseUrl")?.to_owned(),
            ws_base_url: field(endpoint, "wsBaseUrl")?.to_owned(),
            provider_kind: field(endpoint, "providerKind").unwrap_or_default().to_owned(),
            linked_at: field(value, "linkedAt").unwrap_or_default().to_owned(),
        })
    }
}

/// `RelayEnvironmentStatusResponse`.
#[derive(Clone, Debug, PartialEq)]
pub struct RelayStatus {
    pub online: bool,
    pub http_base_url: String,
    pub ws_base_url: String,
    pub provider_kind: String,
    pub descriptor: Option<Value>,
    pub error: Option<String>,
    pub endpoint_failure: Option<String>,
    pub endpoint_status: Option<u16>,
    pub tunnel_released: bool,
}

impl RelayStatus {
    pub fn health(&self) -> crate::environment::diagnosis::RelayHealth {
        crate::environment::diagnosis::RelayHealth {
            offline: !self.online,
            endpoint_failure: self.endpoint_failure.clone(),
            endpoint_status: self.endpoint_status,
            tunnel_released: self.tunnel_released,
        }
    }

    /// `relayOfflineReasonMessage`.
    pub fn offline_reason(&self) -> Option<&'static str> {
        (!self.online && self.tunnel_released).then_some(
            "Offline for a while, so its T3 Connect tunnel was removed. Start T3 Code on that computer and update it to the latest version to reconnect.",
        )

    }
}

/// `validateStatus`: the status must be for the listed environment and endpoint.
pub fn parse_status(environment: &RelayEnvironment, value: &Value) -> Result<RelayStatus, Failure> {
    let blocked = |detail: &str| Failure::blocked(Reason::Configuration, detail);
    if field(value, "environmentId") != Some(environment.environment_id.as_str()) {
        return Err(blocked(&t("Relay returned status for a different environment.")));
    }
    let endpoint = value.get("endpoint").cloned().unwrap_or(Value::Null);
    if field(&endpoint, "httpBaseUrl") != Some(environment.http_base_url.as_str())
        || field(&endpoint, "wsBaseUrl") != Some(environment.ws_base_url.as_str())
        || field(&endpoint, "providerKind").unwrap_or_default() != environment.provider_kind
    {
        return Err(blocked(&t("Relay returned status for a different environment endpoint.")));
    }
    let descriptor = value.get("descriptor").filter(|d| d.is_object()).cloned();
    if descriptor
        .as_ref()
        .is_some_and(|d| field(d, "environmentId") != Some(environment.environment_id.as_str()))
    {
        return Err(blocked(&t("Relay returned a descriptor for a different environment.")));
    }
    Ok(RelayStatus {
        online: field(value, "status") == Some("online"),
        http_base_url: environment.http_base_url.clone(),
        ws_base_url: environment.ws_base_url.clone(),
        provider_kind: environment.provider_kind.clone(),
        descriptor,
        error: field(value, "error").map(str::to_owned),
        endpoint_failure: field(value, "endpointFailure").map(str::to_owned),
        endpoint_status: value.get("endpointStatus").and_then(Value::as_u64).map(|s| s as u16),
        tunnel_released: field(value, "offlineReason") == Some("tunnel_released"),
    })
}

/// The relay client, bound to this device's key and the configured relay.
pub struct Relay<'a> {
    pub connect: &'a Connect,
    pub http: &'a reqwest::Client,
    pub relay_url: &'a str,
}

impl Relay<'_> {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.relay_url)
    }

    pub async fn list_environments(&self, clerk_token: &str) -> Result<Vec<RelayEnvironment>, RelayError> {
        let body = send(self.http.get(self.url("/v1/environments")).bearer_auth(clerk_token)).await?;
        Ok(body
            .get("environments")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(RelayEnvironment::parse).collect())
            .unwrap_or_default())
    }

    /// `exchangeAccessToken`: a Clerk token for a relay DPoP access token with `scopes`.
    async fn exchange(&self, clerk_token: &str, scopes: &[&str]) -> Result<(String, i64), RelayError> {
        let key = self.connect.key().ok_or_else(|| {
            RelayError::Device(t("Could not load relay DPoP proof key."))
        })?;
        let url = self.url("/v1/client/dpop-token");
        let proof = key
            .proof("POST", &url, None)
            .ok_or_else(|| RelayError::Device(t("Could not create relay token DPoP proof.")))?;
        let scope = scopes.join(" ");
        let form = [
            ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
            ("subject_token", clerk_token),
            ("subject_token_type", "urn:ietf:params:oauth:token-type:jwt"),
            ("requested_token_type", "urn:ietf:params:oauth:token-type:access_token"),
            ("resource", self.relay_url),
            ("scope", scope.as_str()),
            ("client_id", CLIENT_ID),
        ];
        let body = send(self.http.post(url).header("dpop", proof).form(&form)).await?;
        let token = field(&body, "access_token")
            .ok_or_else(|| RelayError::Device("The relay sent no access token.".into()))?
            .to_owned();
        if !scope_set_equals(field(&body, "scope").unwrap_or_default(), scopes) {
            return Err(RelayError::UnexpectedScopes);
        }
        let expires_in = body.get("expires_in").and_then(Value::as_i64).unwrap_or(0);
        Ok((token, crate::auth::now_ms() as i64 + expires_in * 1_000))
    }

    /// `obtainAccessToken`: a cached relay token for this account, key and scopes, or a new one.
    async fn access_token(&self, clerk_token: &str, account_id: &str, scopes: &[&str]) -> Result<String, RelayError> {
        let key = self.connect.key().ok_or_else(|| {
            RelayError::Device(t("Could not load relay DPoP proof key."))
        })?;
        let thumbprint = key.thumbprint().to_owned();
        let now = crate::auth::now_ms() as i64;
        let matches = |token: &RelayToken, now: i64| {
            token.account_id == account_id
                && token.relay_url == self.relay_url
                && token.thumbprint == thumbprint
                && token.expires_at_millis > now + 5_000
                && scopes.iter().all(|scope| token.scopes.iter().any(|s| s == scope))
        };
        if let Some(token) = self
            .connect
            .read(|d| d.relay_tokens.iter().find(|t| matches(t, now)).cloned())
        {
            return Ok(token.access_token);
        }
        let (access_token, expires_at_millis) = self.exchange(clerk_token, scopes).await?;
        self.connect.update(|d| {
            let now = crate::auth::now_ms() as i64;
            d.relay_tokens.retain(|t| t.expires_at_millis > now + 5_000);
            d.relay_tokens.push(RelayToken {
                account_id: account_id.to_owned(),
                relay_url: self.relay_url.to_owned(),
                thumbprint: thumbprint.clone(),
                scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
                access_token: access_token.clone(),
                expires_at_millis,
            });
        });
        Ok(access_token)
    }

    /// `runDpopRequest`: a DPoP request whose token, when the relay rejects it, refreshes once.
    async fn dpop_request(
        &self,
        clerk_token: &str,
        account_id: &str,
        scopes: &[&str],
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, RelayError> {
        let url = self.url(path);
        let mut refresh = true;
        loop {
            let token = self.access_token(clerk_token, account_id, scopes).await?;
            let key = self.connect.key().ok_or_else(|| {
                RelayError::Device(t("Could not load relay DPoP proof key."))
            })?;
            let proof = key.proof("POST", &url, Some(&token)).ok_or_else(|| {
                RelayError::Device(t("Could not create relay request DPoP proof."))
            })?;
            let mut request = self
                .http
                .post(&url)
                .header("authorization", format!("DPoP {token}"))
                .header("dpop", proof);
            if let Some(body) = &body {
                request = request.json(body);
            }
            match send(request).await {
                Err(error) if error.rejected_access_token() => {
                    self.connect.update(|d| d.relay_tokens.retain(|t| t.access_token != token));
                    if !refresh {
                        return Err(error);
                    }
                    refresh = false;
                }
                result => return result,
            }
        }
    }

    pub async fn environment_status(
        &self,
        clerk_token: &str,
        account_id: &str,
        environment: &RelayEnvironment,
    ) -> Result<RelayStatus, Failure> {
        let path = format!("/v1/environments/{}/status", encode_path(&environment.environment_id));
        let body = self
            .dpop_request(clerk_token, account_id, &[STATUS_SCOPE, CONNECT_SCOPE], &path, None)
            .await
            .map_err(|error| map_relay_error(&error, "get relay environment status"))?;
        parse_status(environment, &body)
    }

    /// `connectEnvironment`: a one-time bootstrap credential the environment mints for this
    /// device's key, and the endpoint to spend it at.
    pub async fn connect_environment(
        &self,
        clerk_token: &str,
        account_id: &str,
        environment_id: &str,
    ) -> Result<(super::store::Endpoint, String), Failure> {
        let thumbprint = self
            .connect
            .key()
            .map(|key| key.thumbprint().to_owned())
            .unwrap_or_default();
        let path = format!("/v1/environments/{}/connect", encode_path(environment_id));
        let body = self
            .dpop_request(
                clerk_token,
                account_id,
                &[CONNECT_SCOPE],
                &path,
                Some(json!({ "clientKeyThumbprint": thumbprint })),
            )
            .await
            .map_err(|error| map_relay_error(&error, "connect relay environment"))?;
        if field(&body, "environmentId") != Some(environment_id) {
            let actual = field(&body, "environmentId").unwrap_or_default();
            return Err(crate::environment::connect::authorize::environment_mismatch(environment_id, actual));
        }
        let endpoint = body.get("endpoint").cloned().unwrap_or(Value::Null);
        let (Some(http_base_url), Some(ws_base_url), Some(credential)) = (
            field(&endpoint, "httpBaseUrl"),
            field(&endpoint, "wsBaseUrl"),
            field(&body, "credential"),
        ) else {
            return Err(Failure::transient(
                Reason::RelayUnavailable,
                t("Could not connect relay environment."),
            )
            .at(Hop::Relay)
            .because("relay_error"));
        };
        Ok((
            super::store::Endpoint {
                http_base_url: http_base_url.to_owned(),
                ws_base_url: ws_base_url.to_owned(),
            },
            credential.to_owned(),
        ))
    }
}

/// The account calls (`ManagedRelayClient`), each with the account's Clerk token.
impl Relay<'_> {
    /// `listDevicesV2`.
    pub async fn list_devices(&self, clerk_token: &str) -> Result<Vec<Value>, RelayError> {
        let body = send(self.http.get(self.url("/v2/client/devices")).bearer_auth(clerk_token)).await?;
        Ok(body.get("devices").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// `getT3ChatLink`.
    pub async fn t3chat_link(&self, clerk_token: &str) -> Result<Value, RelayError> {
        send(self.http.get(self.url("/v1/client/t3chat-link")).bearer_auth(clerk_token)).await
    }

    /// `createT3ChatLinkRequest`: the t3.chat page where the user confirms the link.
    pub async fn create_t3chat_link_request(&self, clerk_token: &str) -> Result<String, RelayError> {
        let body = send(self.http.post(self.url("/v1/client/t3chat-link-requests")).bearer_auth(clerk_token)).await?;
        field(&body, "url")
            .map(str::to_owned)
            .ok_or_else(|| RelayError::Device(t("Try again.")))
    }

    /// `unlinkT3Chat`.
    pub async fn unlink_t3chat(&self, clerk_token: &str) -> Result<(), RelayError> {
        send(self.http.delete(self.url("/v1/client/t3chat-link")).bearer_auth(clerk_token)).await.map(|_| ())
    }

    /// `unlinkEnvironment`: removes the environment from the account, with its tunnel.
    pub async fn unlink_environment(&self, clerk_token: &str, environment_id: &str) -> Result<(), RelayError> {
        let path = format!("/v1/client/environment-links/{}", encode_path(environment_id));
        send(self.http.delete(self.url(&path)).bearer_auth(clerk_token)).await.map(|_| ())
    }

    /// `createEnvironmentLinkChallenge`.
    pub async fn create_link_challenge(&self, clerk_token: &str, managed_tunnels: bool) -> Result<Value, RelayError> {
        let payload = json!({
            "notificationsEnabled": true,
            "liveActivitiesEnabled": true,
            "managedTunnelsEnabled": managed_tunnels,
        });
        send(
            self.http
                .post(self.url("/v1/client/environment-link-challenges"))
                .bearer_auth(clerk_token)
                .json(&payload),
        )
        .await
    }

    /// `linkEnvironment`: the environment's signed proof for the challenge links it.
    pub async fn link_environment(&self, clerk_token: &str, proof: Value, managed_tunnels: bool) -> Result<Value, RelayError> {
        let payload = json!({
            "proof": proof,
            "notificationsEnabled": true,
            "liveActivitiesEnabled": true,
            "managedTunnelsEnabled": managed_tunnels,
        });
        send(self.http.post(self.url("/v1/client/environment-links")).bearer_auth(clerk_token).json(&payload)).await
    }
}

fn encode_path(segment: &str) -> String {
    url::form_urlencoded::byte_serialize(segment.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relay_failure(body: Value) -> Failure {
        map_relay_error(&RelayError::from_body(Some(403), &body, None), "connect relay environment")
    }

    #[test]
    fn relay_refusals_map_to_their_hops_and_causes() {
        let unlinked = relay_failure(json!({
            "_tag": "RelayEnvironmentConnectNotAuthorizedError",
            "code": "environment_connect_not_authorized",
            "reason": "environment_link_not_found",
            "traceId": "t1",
        }));
        assert!(unlinked.blocked);
        assert_eq!(unlinked.hop, Some(Hop::Relay));
        assert_eq!(unlinked.cause, Some("not_linked"));
        assert_eq!(unlinked.trace_id.as_deref(), Some("t1"));
        assert!(unlinked.detail.starts_with("Relay has no active link"));

        let pending = relay_failure(json!({
            "_tag": "RelayEnvironmentConnectNotAuthorizedError",
            "reason": "managed_endpoint_allocation_not_ready",
            "traceId": "t2",
        }));
        assert!(!pending.blocked);
        assert_eq!((pending.hop, pending.cause), (Some(Hop::Tunnel), Some("tunnel_pending")));

        let clock = relay_failure(json!({
            "_tag": "RelayAuthInvalidError",
            "reason": "invalid_dpop",
            "dpopFailureReason": "time_window",
            "traceId": "t3",
        }));
        assert_eq!(clock.cause, Some("clock_skew"));
        assert!(clock.detail.ends_with(DPOP_CLOCK_HINT));

        let down = relay_failure(json!({
            "_tag": "RelayEnvironmentEndpointUnavailableError",
            "reason": "endpoint_request_failed",
            "endpointFailure": "tunnel_down",
            "endpointStatus": 530,
            "traceId": "t4",
        }));
        assert_eq!((down.hop, down.cause, down.http_status), (Some(Hop::Tunnel), Some("tunnel_down"), Some(530)));
        assert_eq!(down.via, Some(Via::Relay));
    }

    #[test]
    fn unexplained_answers_and_lost_requests_name_the_relay() {
        let gateway = map_relay_error(
            &RelayError::from_body(Some(504), &Value::Null, Some("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01")),
            "connect relay environment",
        );
        assert_eq!(gateway.cause, Some("relay_error"));
        assert_eq!(gateway.trace_id.as_deref(), Some("0af7651916cd43dd8448eb211c80319c"));
        assert!(gateway.detail.contains("HTTP 504"));
        let lost = map_relay_error(&RelayError::transport("dns"), "list relay-managed environments");
        assert_eq!(lost.detail, format!("Could not list relay-managed environments. {NETWORK_BLOCKING_HINT}"));
        assert_eq!(lost.cause, None);
        assert_eq!(lost.hop, Some(Hop::Relay));
    }

    #[test]
    fn statuses_must_describe_the_listed_endpoint() {
        let environment = RelayEnvironment {
            environment_id: "env-1".into(),
            label: "Mac mini".into(),
            http_base_url: "https://a.t3.codes/".into(),
            ws_base_url: "wss://a.t3.codes/".into(),
            provider_kind: "cloudflare".into(),
            linked_at: String::new(),
        };
        let endpoint = json!({"httpBaseUrl": "https://a.t3.codes/", "wsBaseUrl": "wss://a.t3.codes/", "providerKind": "cloudflare"});
        let status = parse_status(
            &environment,
            &json!({"environmentId": "env-1", "endpoint": endpoint, "status": "offline", "checkedAt": "x", "offlineReason": "tunnel_released"}),
        )
        .unwrap();
        assert!(!status.online && status.tunnel_released);
        assert!(status.offline_reason().is_some());
        let moved = json!({"environmentId": "env-1", "endpoint": {"httpBaseUrl": "https://b.t3.codes/", "wsBaseUrl": "wss://a.t3.codes/", "providerKind": "cloudflare"}, "status": "online"});
        assert_eq!(
            parse_status(&environment, &moved).unwrap_err().detail,
            "Relay returned status for a different environment endpoint."
        );
        assert!(scope_set_equals("environment:status environment:connect", &[STATUS_SCOPE, CONNECT_SCOPE]));
        assert!(!scope_set_equals("environment:status", &[STATUS_SCOPE, CONNECT_SCOPE]));
    }
}
