//! The environments this client connects to, as `packages/client-runtime/src/connection` models
//! them: the bundled local server (the primary) and saved remote ones, each reached over one of
//! its saved routes and supervised on its own.

pub mod account;
pub mod approvals;
pub mod catalog;
pub mod cloud;
pub mod connect;
pub mod diagnosis;
pub mod dial;
pub mod fleet;
pub mod grouping;
pub mod link_batch;
pub mod pairing;
pub mod pr_routing;
pub mod routes;
pub mod search;
pub mod ssh;
pub mod store;

use crate::i18n::{t, t_with};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, LazyLock};

/// Names an environment inside this client: `primary` for the server this app runs
/// (`PRIMARY_LOCAL_ENVIRONMENT_ID`), the server's own environment id for a saved one.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EnvId(Arc<str>);

static PRIMARY: LazyLock<EnvId> = LazyLock::new(|| EnvId(Arc::from("primary")));

impl EnvId {
    pub fn primary() -> Self {
        PRIMARY.clone()
    }

    pub fn new(id: &str) -> Self {
        if id == "primary" {
            return Self::primary();
        }
        Self(Arc::from(id))
    }

    pub fn is_primary(&self) -> bool {
        Arc::ptr_eq(&self.0, &PRIMARY.0) || &*self.0 == "primary"
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for EnvId {
    fn default() -> Self {
        Self::primary()
    }
}

impl std::fmt::Debug for EnvId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EnvId({})", self.0)
    }
}

impl std::fmt::Display for EnvId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for EnvId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for EnvId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::new(&String::deserialize(deserializer)?))
    }
}

/// `EnvironmentConnectionPhase` (`connection/presentation.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Available,
    Connecting,
    Reconnecting,
    Connected,
    Error,
    Unsupported,
}

/// `ConnectionHop`: where on the way to an environment something failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hop {
    Device,
    Relay,
    Tunnel,
    Server,
}

/// `ConnectionTransientReason` and `ConnectionBlockedReason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Network,
    Timeout,
    Transport,
    RemoteUnavailable,
    ApprovalPending,
    Authentication,
    Configuration,
    Permission,
    Unsupported,
    EndpointUnavailable,
    RelayUnavailable,
    /// The T3 Connect sign-in is still loading.
    SessionPending,
    /// Native only: a T3 Connect route while this device is signed out of T3 Connect.
    SignedOut,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Network => "network",
            Reason::Timeout => "timeout",
            Reason::Transport => "transport",
            Reason::RemoteUnavailable => "remote-unavailable",
            Reason::ApprovalPending => "approval-pending",
            Reason::Authentication => "authentication",
            Reason::Configuration => "configuration",
            Reason::Permission => "permission",
            Reason::Unsupported => "unsupported",
            Reason::EndpointUnavailable => "endpoint-unavailable",
            Reason::RelayUnavailable => "relay-unavailable",
            Reason::SessionPending => "session-pending",
            Reason::SignedOut => "signed-out",
        }
    }
}

/// The failure's `via`: which kind of route carried the attempt, when the hop alone does not
/// say (T3 Code on the host can fail behind the tunnel or on a direct route).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Relay,
    Direct,
}

/// `ConnectionTransientError` / `ConnectionBlockedError`: a blocked failure waits for the user
/// (a retry, a re-pair) instead of backing off.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub blocked: bool,
    pub reason: Reason,
    pub detail: String,
    pub hop: Option<Hop>,
    pub via: Option<Via>,
    /// `ConnectionFailureCause`: the relay's endpoint failure, or a cause the client named.
    pub cause: Option<&'static str>,
    pub http_status: Option<u16>,
    pub trace_id: Option<String>,
    /// The code this device shows while the host decides whether to trust it.
    pub verification_code: Option<String>,
    pub server_update_required: bool,
}

impl Failure {
    pub fn transient(reason: Reason, detail: impl Into<String>) -> Self {
        Self {
            blocked: false,
            reason,
            detail: detail.into(),
            hop: None,
            via: None,
            cause: None,
            http_status: None,
            trace_id: None,
            verification_code: None,
            server_update_required: false,
        }
    }

    pub fn blocked(reason: Reason, detail: impl Into<String>) -> Self {
        Self {
            blocked: true,
            ..Self::transient(reason, detail)
        }
    }

    pub fn at(mut self, hop: Hop) -> Self {
        self.hop = Some(hop);
        self
    }

    pub fn via(mut self, via: Via) -> Self {
        self.via = Some(via);
        self
    }

    pub fn because(mut self, cause: &'static str) -> Self {
        self.cause = Some(cause);
        self
    }

    /// `isHostCredentialRefusal`: the host itself answered and refused this device's credential,
    /// which pairing again fixes.
    pub fn is_host_credential_refusal(&self) -> bool {
        self.blocked
            && self.hop == Some(Hop::Server)
            && matches!(self.reason, Reason::Authentication | Reason::Permission)
            && self.cause != Some("clock_skew")
    }

    /// `mapRemoteEnvironmentError` for an HTTP answer: the server's tagged error by status.
    pub fn from_status(status: u16, body: &serde_json::Value) -> Self {
        let code = body.get("code").and_then(serde_json::Value::as_str);
        let trace_id = body
            .get("traceId")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let failure = match status {
            401 => Self::blocked(Reason::Authentication, t("The environment credential is invalid.")),
            403 if code == Some("connect_approval_pending") => Self::transient(
                Reason::ApprovalPending,
                t("This device is waiting for approval on the host."),
            ),
            403 => Self::blocked(
                Reason::Permission,
                t("The environment credential does not grant the required access."),
            ),
            400 => Self::blocked(
                Reason::Configuration,
                t("The environment rejected the authentication request."),
            ),
            404 => Self::blocked(
                Reason::Configuration,
                t("The environment endpoint could not be found."),
            ),
            _ => Self::transient(
                Reason::RemoteUnavailable,
                body.get("message")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("The environment answered {status}.")),
            ),
        };
        Self {
            http_status: Some(status),
            trace_id,
            ..failure.at(Hop::Server)
        }
    }

    /// A request that never got an answer.
    pub fn from_request(error: &reqwest::Error) -> Self {
        let reason = if error.is_timeout() {
            Reason::Timeout
        } else {
            Reason::Network
        };
        Self::transient(reason, format!("{error}")).at(Hop::Server)
    }
}

/// `SupervisorConnectionState`, what the client thread reports for each environment.
#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorState {
    pub phase: SupervisorPhase,
    pub attempt: u32,
    pub last_failure: Option<Failure>,
    /// Unix milliseconds of the next attempt while backing off.
    pub retry_at: Option<i64>,
    /// The route carrying the connection while connected.
    pub active_route: Option<String>,
    /// Saved routes whose host refused this device's credential on the way.
    pub refused_routes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorPhase {
    Available,
    Connecting,
    Backoff,
    Connected,
    Blocked,
}

impl Default for SupervisorState {
    fn default() -> Self {
        Self {
            phase: SupervisorPhase::Available,
            attempt: 0,
            last_failure: None,
            retry_at: None,
            active_route: None,
            refused_routes: Vec::new(),
        }
    }
}

impl SupervisorState {
    /// `presentConnectionState`.
    pub fn phase(&self) -> Phase {
        let approval = self
            .last_failure
            .as_ref()
            .is_some_and(|f| f.reason == Reason::ApprovalPending);
        match self.phase {
            SupervisorPhase::Connecting | SupervisorPhase::Backoff if approval => {
                Phase::Reconnecting
            }
            SupervisorPhase::Available => Phase::Available,
            SupervisorPhase::Connecting if self.attempt <= 1 && self.last_failure.is_none() => {
                Phase::Connecting
            }
            SupervisorPhase::Connecting | SupervisorPhase::Backoff => Phase::Reconnecting,
            SupervisorPhase::Connected => Phase::Connected,
            SupervisorPhase::Blocked
                if self
                    .last_failure
                    .as_ref()
                    .is_some_and(|f| f.reason == Reason::Unsupported) =>
            {
                Phase::Unsupported
            }
            SupervisorPhase::Blocked => Phase::Error,
        }
    }

    pub fn awaiting_approval(&self) -> bool {
        matches!(
            self.phase,
            SupervisorPhase::Connecting | SupervisorPhase::Backoff
        ) && self
            .last_failure
            .as_ref()
            .is_some_and(|f| f.reason == Reason::ApprovalPending)
    }

    pub fn error(&self) -> Option<&str> {
        match self.phase {
            SupervisorPhase::Connected | SupervisorPhase::Available => None,
            _ => self.last_failure.as_ref().map(|f| f.detail.as_str()),
        }
    }
}

/// `retryDelayMs`: jittered, capped exponential backoff (1s base, 5 minutes at most).
pub fn retry_delay_ms(failures: u32, random: f64) -> u64 {
    const BASE: f64 = 1_000.;
    const MAX: f64 = 300_000.;
    let ceiling = MAX.min(BASE * 2f64.powi(failures.min(30) as i32 + 1));
    (ceiling / 2. + ceiling / 2. * random).round() as u64
}

/// `SESSION_LOSS_RETRY_DELAY_MS`: the first loss of a live session retries almost at once.
pub const SESSION_LOSS_RETRY_MS: u64 = 250;
/// `APPROVAL_PENDING_RETRY_DELAY_MS`: someone is approving this device on the host.
pub const APPROVAL_RETRY_MS: u64 = 4_000;
/// `APPROVAL_PENDING_FAST_RETRIES`: past ten minutes nobody is approving it.
pub const APPROVAL_FAST_RETRIES: u32 = 150;
/// `BACKOFF_RESET_AFTER_MS`: a session that stayed up this long resets the ladder.
pub const BACKOFF_RESET_AFTER_MS: u64 = 30_000;

/// `ORCHESTRATION_PROTOCOL_VERSION`.
pub const ORCHESTRATION_PROTOCOL_VERSION: u64 = 2;

/// `orchestrationProtocolCompatibilityError`: a server on another wire protocol cannot serve
/// this client. Servers shipped before negotiation speak the original one.
pub fn compatibility_failure(descriptor: &serde_json::Value) -> Option<Failure> {
    let version = descriptor
        .get("orchestrationProtocolVersion")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1);
    let host = descriptor
        .get("label")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("this host");
    if version == ORCHESTRATION_PROTOCOL_VERSION {
        return None;
    }
    if version > ORCHESTRATION_PROTOCOL_VERSION {
        return Some(Failure::blocked(
            Reason::Unsupported,
            t_with(
                "This client is not supported by this server. Update your app or use a compatible release to connect to {host}.",
                &[("host", host)],
            ),
        ));
    }
    let capabilities = descriptor.get("capabilities");
    let self_update = capabilities.and_then(|c| c.get("serverSelfUpdate")).and_then(serde_json::Value::as_str);
    let desktop_update = capabilities
        .and_then(|c| c.get("desktopAppUpdate"))
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    let mut failure = Failure::blocked(
        Reason::Unsupported,
        t_with(
            "This client requires a newer server. Update T3 Code on {host} to connect.",
            &[("host", host)],
        ),
    );
    failure.server_update_required =
        self_update.is_some_and(|mode| mode != "desktop-managed" || desktop_update);
    Some(failure)
}

/// `resolveEnvironmentMachineKind`: the icon the user picked (`settings.environmentIcon`), else
/// what the platform reports (`environment.platform.machine`), else a server.
pub fn machine_kind(environment: Option<&serde_json::Value>, settings: Option<&serde_json::Value>) -> &'static str {
    // `??`: an unset icon is `null` in the settings, which falls through to the platform's.
    let picked = settings
        .and_then(|s| s.get("environmentIcon"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            environment
                .and_then(|e| e.pointer("/platform/machine"))
                .and_then(serde_json::Value::as_str)
        });
    match picked {
        Some("cloud") => "cloud",
        Some("linux") => "linux",
        Some("desktop") => "desktop",
        Some("laptop") => "laptop",
        Some("mac-mini") => "mac-mini",
        Some("mac-studio") => "mac-studio",
        _ => "server",
    }
}

/// `EnvironmentMachineIcon`: the Lucide icon for a machine kind. The web draws Linux, Mac mini
/// and Mac Studio glyphs of its own; those use the nearest Lucide icon here.
pub fn machine_icon(kind: &str) -> gpui_kit::assets::IconName {
    use gpui_kit::assets::IconName as Lucide;
    match kind {
        "cloud" => Lucide::Cloud,
        "desktop" | "mac-mini" | "mac-studio" => Lucide::Monitor,
        "laptop" => Lucide::Laptop,
        _ => Lucide::Server,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_icon_falls_back_to_the_platform_machine() {
        let environment = serde_json::json!({"platform": {"machine": "cloud"}});
        let settings = serde_json::json!({"environmentIcon": null});
        assert_eq!(machine_kind(Some(&environment), Some(&settings)), "cloud");
        let picked = serde_json::json!({"environmentIcon": "laptop"});
        assert_eq!(machine_kind(Some(&environment), Some(&picked)), "laptop");
        assert_eq!(machine_kind(None, None), "server");
    }

    #[test]
    fn primary_is_shared_and_round_trips() {
        let a = EnvId::primary();
        assert!(a.is_primary());
        assert_eq!(EnvId::new("primary"), a);
        let json = serde_json::to_string(&EnvId::new("env-1")).unwrap();
        assert_eq!(json, "\"env-1\"");
        let back: EnvId = serde_json::from_str(&json).unwrap();
        assert_eq!(back.as_str(), "env-1");
        assert!(!back.is_primary());
    }

    #[test]
    fn backoff_doubles_to_a_cap_with_jitter() {
        assert_eq!(retry_delay_ms(0, 0.), 1_000);
        assert_eq!(retry_delay_ms(0, 1.), 2_000);
        assert_eq!(retry_delay_ms(1, 0.), 2_000);
        assert_eq!(retry_delay_ms(20, 1.), 300_000);
        assert_eq!(retry_delay_ms(20, 0.), 150_000);
    }

    #[test]
    fn statuses_map_to_the_runtime_errors() {
        let invalid = Failure::from_status(401, &serde_json::json!({"traceId": "t"}));
        assert!(invalid.blocked);
        assert_eq!(invalid.reason, Reason::Authentication);
        assert_eq!(invalid.trace_id.as_deref(), Some("t"));
        let pending =
            Failure::from_status(403, &serde_json::json!({"code": "connect_approval_pending"}));
        assert!(!pending.blocked);
        assert_eq!(pending.reason, Reason::ApprovalPending);
        assert!(Failure::from_status(403, &serde_json::Value::Null).blocked);
        assert!(!Failure::from_status(502, &serde_json::Value::Null).blocked);
    }

    #[test]
    fn presented_phase_follows_the_supervisor() {
        let mut state = SupervisorState {
            phase: SupervisorPhase::Connecting,
            attempt: 1,
            ..Default::default()
        };
        assert_eq!(state.phase(), Phase::Connecting);
        state.last_failure = Some(Failure::transient(Reason::Network, "down"));
        assert_eq!(state.phase(), Phase::Reconnecting);
        state.phase = SupervisorPhase::Blocked;
        state.last_failure = Some(Failure::blocked(Reason::Authentication, "no"));
        assert_eq!(state.phase(), Phase::Error);
        state.phase = SupervisorPhase::Backoff;
        state.last_failure = Some(Failure::transient(Reason::ApprovalPending, "wait"));
        assert!(state.awaiting_approval());
        assert_eq!(state.phase(), Phase::Reconnecting);
    }
}
