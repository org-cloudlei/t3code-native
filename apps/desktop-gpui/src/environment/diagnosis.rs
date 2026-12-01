//! What failed on the way to an environment, in order, and what to try
//! (`presentConnectionDiagnosis` in `connection/diagnosis.ts`).

use super::{Failure, Hop, Reason, SupervisorPhase, SupervisorState, Via};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HopResult {
    Ok,
    Failed,
    Unchecked,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnosis {
    pub headline: String,
    pub hops: Vec<(Hop, String, HopResult)>,
    pub steps: Vec<String>,
    pub facts: Vec<(String, String)>,
    pub more_info_url: Option<String>,
}

/// The relay's last health check (`RelayEnvironmentStatusResponse`), which can name a cause
/// before any connect attempt.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelayHealth {
    pub offline: bool,
    pub endpoint_failure: Option<String>,
    pub endpoint_status: Option<u16>,
    pub tunnel_released: bool,
}

struct Located {
    hop: Hop,
    cause: Option<String>,
    /// The failure named no hop, so the hops before this one were never probed.
    guessed: bool,
}

const NOT_ANSWERING: [&str; 2] = ["origin_unreachable", "invalid_response"];

fn locate(failure: Option<&Failure>, via: Via, relay: Option<&RelayHealth>) -> Option<Located> {
    let located = |hop, cause: Option<&str>| Located {
        hop,
        cause: cause.map(str::to_owned),
        guessed: false,
    };
    if let Some(failure) = failure {
        if failure.server_update_required || failure.reason == Reason::Unsupported {
            return Some(located(Hop::Server, Some("outdated")));
        }
        if failure.reason == Reason::SessionPending {
            return Some(located(Hop::Device, Some("session_pending")));
        }
        if failure.reason == Reason::SignedOut {
            return Some(located(Hop::Relay, Some("signed_out")));
        }
        if let Some(hop) = failure.hop {
            return Some(located(hop, failure.cause));
        }
        let via = failure.via.unwrap_or(via);
        return Some(Located {
            hop: if unreachable(Some(failure)) && via == Via::Relay {
                Hop::Tunnel
            } else {
                Hop::Server
            },
            cause: None,
            guessed: true,
        });
    }
    let status = relay.filter(|status| status.offline)?;
    if status.tunnel_released {
        return Some(located(Hop::Tunnel, Some("released")));
    }
    let cause = status.endpoint_failure.as_deref();
    let hop = if cause.is_some_and(|c| NOT_ANSWERING.contains(&c)) {
        Hop::Server
    } else {
        Hop::Tunnel
    };
    Some(located(hop, cause))
}

fn unreachable(failure: Option<&Failure>) -> bool {
    failure.is_some_and(|failure| {
        matches!(
            failure.reason,
            Reason::Network | Reason::Transport | Reason::Timeout
        )
    })
}

fn refused(failure: Option<&Failure>) -> bool {
    failure.is_some_and(|f| matches!(f.reason, Reason::Authentication | Reason::Permission))
}

fn authentication(failure: Option<&Failure>) -> bool {
    failure.is_some_and(|f| f.reason == Reason::Authentication)
}

fn headline(host: &str, located: &Located, failure: Option<&Failure>) -> String {
    match located.cause.as_deref() {
        Some("session_pending") => return "This device is still loading its T3 Connect sign-in".into(),
        Some("approval_pending") => {
            return format!("{host} is waiting for someone to approve this device");
        }
        Some("outdated") => return format!("{host} runs an older T3 Code"),
        Some("signed_out") => return format!("Sign in to T3 Connect to reach {host}"),
        Some("clock_skew") => return "This device's clock is off".into(),
        Some("not_linked") => return format!("{host} is not linked to your T3 Connect account"),
        Some("relay_error") => return "T3 Connect returned an error".into(),
        Some("tunnel_pending") => return format!("{host}'s tunnel is still being set up"),
        Some("tunnel_not_enabled") => return format!("T3 Connect is not turned on for {host}"),
        Some("released" | "tunnel_down") => return format!("{host}'s tunnel is offline"),
        Some("origin_unreachable") => {
            return format!("Tunnel works, but T3 Code on {host} did not answer");
        }
        Some("invalid_response") => return format!("T3 Code on {host} sent an unexpected answer"),
        Some("dns") => return format!("{host}'s tunnel address did not resolve"),
        Some("tls") => return format!("Secure connection to {host}'s tunnel failed"),
        Some("refused") => return format!("{host}'s tunnel refused the connection"),
        Some("timeout") => return format!("{host} did not answer in time"),
        _ => {}
    }
    match located.hop {
        Hop::Device => "This device could not prepare the connection".into(),
        Hop::Relay if authentication(failure) => "T3 Connect did not accept this device's sign-in".into(),
        Hop::Relay => "This device can't reach T3 Connect".into(),
        // The relay already reached the host when this device fails on its own.
        Hop::Tunnel if unreachable(failure) => format!("This device can't reach {host}'s tunnel"),
        Hop::Tunnel => format!("T3 Connect could not reach {host}'s tunnel"),
        Hop::Server if refused(failure) => format!("T3 Code on {host} did not accept this device"),
        Hop::Server => format!("T3 Code on {host} did not answer"),
    }
}

fn steps(host: &str, located: &Located, failure: Option<&Failure>) -> Vec<String> {
    let check_host =
        format!("On {host}, check Settings > Sharing & access or run `t3 connect status`.");
    match located.cause.as_deref() {
        Some("session_pending") => {
            return vec![
                "Wait a moment. T3 Code retries on its own.".into(),
                "If it keeps waiting, reload or restart T3 Code on this device.".into(),
            ];
        }
        Some("approval_pending") => {
            let code = failure.and_then(|f| f.verification_code.clone());
            return vec![
                match &code {
                    Some(code) => format!(
                        "On a device already connected to {host}, open Settings > Sharing & access and approve the device showing {code}."
                    ),
                    None => format!(
                        "On a device already connected to {host}, open Settings > Sharing & access and approve this device."
                    ),
                },
                format!(
                    "Or run `t3 auth connect-device approve {}` on {host}.",
                    code.as_deref().unwrap_or("<code>")
                ),
            ];
        }
        Some("outdated") => return vec![format!("Update T3 Code on {host}.")],
        Some("signed_out") => {
            return if super::connect::config().is_some() {
                vec![
                    "Sign in to T3 Connect from Settings.".into(),
                    format!("Or add a direct route to {host}, such as its Tailscale address."),
                ]
            } else {
                vec![
                    "T3 Connect is not available in this build.".into(),
                    format!("Add a direct route to {host}, such as its Tailscale address."),
                ]
            };
        }
        Some("clock_skew") => {
            return vec![format!(
                "Turn on automatic date and time on this device and on {host}, then retry."
            )];
        }
        Some("not_linked") => {
            return vec![
                "Check that this device is signed in to the same T3 Connect account as the host.".into(),
                format!("On {host}, open Settings > Sharing & access and turn T3 Connect on."),
            ];
        }
        Some("tunnel_pending") => {
            return vec!["Wait a minute. T3 Code retries on its own.".into(), check_host];
        }
        Some("relay_error") => {
            return vec![
                "Wait a few minutes. T3 Code retries on its own.".into(),
                "If it keeps failing, copy the diagnostics and report it.".into(),
            ];
        }
        Some("tunnel_not_enabled") => {
            return vec![format!(
                "On {host}, open Settings > Sharing & access and turn T3 Connect on."
            )];
        }
        Some("released" | "tunnel_down") => {
            return vec![
                format!("Make sure {host} is awake and T3 Code is running on it."),
                check_host,
                format!(
                    "A VPN or Tailscale exit node on {host} can block the tunnel (port 7844). Turn it off or allow the tunnel."
                ),
            ];
        }
        Some("origin_unreachable" | "invalid_response") => {
            return vec![format!("Open or restart T3 Code on {host}."), check_host];
        }
        // The relay saw these on its way to the host, so the fix is on the host.
        Some("dns" | "tls" | "refused" | "timeout" | "unknown") => {
            return vec![format!("Make sure {host} is awake and online."), check_host];
        }
        _ => {}
    }
    match located.hop {
        Hop::Device => vec![
            "Restart T3 Code on this device.".into(),
            format!("If it keeps failing, remove {host} from this device and add it again."),
        ],
        Hop::Relay if authentication(failure) => {
            vec!["Sign out of T3 Connect and sign in again.".into()]
        }
        Hop::Relay => vec![
            "Check this device's internet connection.".into(),
            "A VPN, firewall, or ad blocker on this device can block T3 Connect.".into(),
        ],
        Hop::Tunnel if unreachable(failure) => vec![
            "A VPN, firewall, or DNS filter on this device can block the tunnel.".into(),
            "Try another network, or add a direct route such as a Tailscale address.".into(),
        ],
        Hop::Tunnel => vec![format!("Make sure {host} is awake and online."), check_host],
        Hop::Server if authentication(failure) => vec![format!(
            "This device's sign-in to {host} expired or was revoked. Pair it again with a new pairing link from {host}."
        )],
        Hop::Server => vec![
            format!("Make sure T3 Code is running on {host}."),
            "Retry. If it keeps failing, copy the diagnostics.".into(),
        ],
    }
}

fn help_section(located: &Located, failure: Option<&Failure>) -> &'static str {
    match located.cause.as_deref() {
        Some("outdated") => return "the-host-runs-an-older-t3-code",
        Some("clock_skew") => return "the-clock-is-off",
        Some("session_pending" | "approval_pending" | "not_linked" | "tunnel_not_enabled" | "signed_out") => {
            return "sign-in-account-or-link-problems";
        }
        Some("relay_error") => return "t3-connect-returned-an-error",
        Some("released" | "tunnel_down" | "tunnel_pending") => return "the-hosts-tunnel-is-offline",
        Some("origin_unreachable" | "invalid_response") => {
            return "the-tunnel-works-but-t3-code-does-not-answer";
        }
        Some("dns" | "tls" | "refused" | "timeout" | "unknown") => {
            return "the-t3-connect-address-does-not-resolve-or-answer";
        }
        _ => {}
    }
    match located.hop {
        Hop::Device => "this-device-cant-reach-t3-connect",
        Hop::Relay if authentication(failure) => "sign-in-account-or-link-problems",
        Hop::Relay => "this-device-cant-reach-t3-connect",
        Hop::Tunnel if unreachable(failure) => "this-device-cant-reach-t3-connect",
        Hop::Tunnel => "the-hosts-tunnel-is-offline",
        Hop::Server if refused(failure) => "sign-in-account-or-link-problems",
        Hop::Server => "the-tunnel-works-but-t3-code-does-not-answer",
    }
}

pub fn hop_label(hop: Hop, host: &str) -> String {
    match hop {
        Hop::Device => "This device".into(),
        Hop::Relay => "T3 Connect".into(),
        Hop::Tunnel => format!("{host} tunnel"),
        Hop::Server => format!("T3 Code on {host}"),
    }
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}

/// `presentConnectionDiagnosis`: `None` while nothing has failed. `via` is the environment's
/// usual route, used when the failure does not name one.
pub fn present(
    host: &str,
    state: &SupervisorState,
    via: Via,
    relay: Option<&RelayHealth>,
    client_version: &str,
    server_version: Option<&str>,
) -> Option<Diagnosis> {
    if state.phase == SupervisorPhase::Connected {
        return None;
    }
    let failure = state.last_failure.as_ref();
    let located = locate(failure, via, relay)?;
    let relay_path = matches!(located.hop, Hop::Relay | Hop::Tunnel)
        || (failure.is_none() && relay.is_some_and(|status| status.offline))
        || failure.and_then(|f| f.via).unwrap_or(via) == Via::Relay;
    let order: &[Hop] = if relay_path {
        &[Hop::Device, Hop::Relay, Hop::Tunnel, Hop::Server]
    } else {
        &[Hop::Device, Hop::Server]
    };
    let failed = order.iter().position(|h| *h == located.hop).unwrap_or(0);
    let hops = order
        .iter()
        .enumerate()
        .map(|(index, hop)| {
            let result = if index == failed {
                HopResult::Failed
            } else if index < failed && !located.guessed {
                HopResult::Ok
            } else {
                HopResult::Unchecked
            };
            (*hop, hop_label(*hop, host), result)
        })
        .collect();
    // The relay health check only explains the state when no attempt has failed yet.
    let http_status = match failure {
        Some(failure) => failure.http_status,
        None => relay.and_then(|status| status.endpoint_status),
    };
    let mut facts = Vec::new();
    let mut add = |label: &str, value: Option<String>| {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            facts.push((label.to_owned(), value));
        }
    };
    add(
        "Cause",
        located
            .cause
            .clone()
            .or_else(|| failure.map(|f| f.reason.as_str().to_owned())),
    );
    add("HTTP status", http_status.map(|s| s.to_string()));
    add("Attempts", (state.attempt > 0).then(|| state.attempt.to_string()));
    add("Next retry", state.retry_at.map(iso));
    add(
        "Route",
        Some(if relay_path { "T3 Connect" } else { "Direct" }.to_owned()),
    );
    add("App version", Some(client_version.to_owned()));
    add("Host version", server_version.map(str::to_owned));
    add("Error", failure.map(|f| f.detail.clone()));
    add("Trace ID", failure.and_then(|f| f.trace_id.clone()));
    let more_info = relay_path || located.cause.as_deref() == Some("session_pending");
    Some(Diagnosis {
        headline: headline(host, &located, failure),
        hops,
        steps: steps(host, &located, failure),
        facts,
        more_info_url: more_info.then(|| {
            format!(
                "https://github.com/pingdotgg/t3code/blob/main/docs/user/t3-connect-troubleshooting.md#{}",
                help_section(&located, failure)
            )
        }),
    })
}

/// `connectionDiagnosisText`: one plain-text block for bug reports.
pub fn text(host: &str, diagnosis: &Diagnosis) -> String {
    let mut lines = vec![
        format!("T3 Code connection to {host}: {}", diagnosis.headline),
        String::new(),
    ];
    for (_, label, result) in &diagnosis.hops {
        let mark = match result {
            HopResult::Ok => "ok",
            HopResult::Failed => "FAILED",
            HopResult::Unchecked => "not checked",
        };
        lines.push(format!("{label}: {mark}"));
    }
    lines.push(String::new());
    for (label, value) in &diagnosis.facts {
        lines.push(format!("{label}: {value}"));
    }
    if let Some(url) = &diagnosis.more_info_url {
        lines.push(String::new());
        lines.push(format!("More info: {url}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::connect::relay::{RelayError, map_relay_error};
    use super::*;

    fn backoff(failure: Failure) -> SupervisorState {
        SupervisorState {
            phase: SupervisorPhase::Backoff,
            attempt: 3,
            last_failure: Some(failure),
            retry_at: Some(0),
            ..Default::default()
        }
    }

    fn diagnose(state: &SupervisorState, via: Via) -> Option<Diagnosis> {
        present("Mac mini", state, via, None, "1.0.0", None)
    }

    fn results(state: &SupervisorState, via: Via) -> Vec<String> {
        diagnose(state, via)
            .map(|d| {
                d.hops
                    .iter()
                    .map(|(hop, _, result)| {
                        let hop = match hop {
                            Hop::Device => "device",
                            Hop::Relay => "relay",
                            Hop::Tunnel => "tunnel",
                            Hop::Server => "server",
                        };
                        let result = match result {
                            HopResult::Ok => "ok",
                            HopResult::Failed => "failed",
                            HopResult::Unchecked => "unchecked",
                        };
                        format!("{hop}:{result}")
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn unavailable(endpoint_failure: &str) -> Failure {
        let body = serde_json::json!({
            "_tag": "RelayEnvironmentEndpointUnavailableError",
            "code": "environment_endpoint_unavailable",
            "reason": "endpoint_request_failed",
            "endpointFailure": endpoint_failure,
            "endpointStatus": if endpoint_failure == "tunnel_down" { 530 } else { 502 },
            "traceId": "trace-1",
        });
        map_relay_error(&RelayError::from_body(Some(502), &body, None), "connect relay environment")
    }

    #[test]
    fn tells_a_working_tunnel_apart_from_t3_code_not_answering() {
        let state = backoff(unavailable("origin_unreachable"));
        assert_eq!(
            diagnose(&state, Via::Relay).unwrap().headline,
            "Tunnel works, but T3 Code on Mac mini did not answer"
        );
        assert_eq!(
            results(&state, Via::Direct),
            vec!["device:ok", "relay:ok", "tunnel:ok", "server:failed"]
        );
    }

    #[test]
    fn blames_this_device_when_it_cannot_reach_a_tunnel_the_relay_reached() {
        let failure = Failure::transient(Reason::Network, "Failed to fetch")
            .at(Hop::Tunnel)
            .via(Via::Relay);
        let diagnosis = diagnose(&backoff(failure), Via::Direct).unwrap();
        assert_eq!(diagnosis.headline, "This device can't reach Mac mini's tunnel");
        assert_eq!(diagnosis.hops.len(), 4);
        assert!(!diagnosis.steps.join(" ").contains("On Mac mini"));
    }

    #[test]
    fn stops_at_t3_connect_when_this_device_cannot_reach_the_relay() {
        let failure = map_relay_error(&RelayError::transport("Failed to fetch"), "connect relay environment");
        let state = backoff(failure);
        assert_eq!(diagnose(&state, Via::Relay).unwrap().headline, "This device can't reach T3 Connect");
        assert_eq!(
            results(&state, Via::Relay),
            vec!["device:ok", "relay:failed", "tunnel:unchecked", "server:unchecked"]
        );
    }

    #[test]
    fn does_not_blame_this_devices_network_when_t3_connect_answered_with_an_error() {
        let failure = map_relay_error(
            &RelayError::from_body(Some(502), &serde_json::Value::Null, None),
            "connect relay environment",
        );
        let diagnosis = diagnose(&backoff(failure), Via::Relay).unwrap();
        assert_eq!(diagnosis.headline, "T3 Connect returned an error");
        assert!(!diagnosis.steps.join(" ").contains("this device"));
    }

    #[test]
    fn uses_the_relay_health_check_before_any_attempt_fails() {
        let state = SupervisorState::default();
        let health = RelayHealth {
            offline: true,
            endpoint_failure: Some("tunnel_down".into()),
            endpoint_status: Some(530),
            tunnel_released: false,
        };
        let diagnosis = present("Mac mini", &state, Via::Relay, Some(&health), "1", None).unwrap();
        assert_eq!(diagnosis.headline, "Mac mini's tunnel is offline");
        let origin = RelayHealth {
            offline: true,
            endpoint_failure: Some("origin_unreachable".into()),
            ..Default::default()
        };
        let diagnosis = present("Mac mini", &state, Via::Direct, Some(&origin), "1", None).unwrap();
        assert_eq!(diagnosis.hops.len(), 4);
    }

    #[test]
    fn blames_this_device_while_its_t3_connect_sign_in_loads() {
        let failure = Failure::transient(Reason::SessionPending, "Waiting for the T3 Connect sign-in to load.");
        let diagnosis = diagnose(&backoff(failure.clone()), Via::Relay).unwrap();
        assert!(!diagnosis.headline.contains("did not answer"));
        let failed = diagnosis.hops.iter().find(|h| h.2 == HopResult::Failed).unwrap();
        assert_eq!(failed.0, Hop::Device);
        assert!(!diagnosis.steps.join(" ").contains("Mac mini"));
        assert!(diagnosis.more_info_url.unwrap().contains("sign-in-account-or-link-problems"));
        let direct = diagnose(&backoff(failure), Via::Direct).unwrap();
        assert!(direct.more_info_url.unwrap().contains("sign-in-account-or-link-problems"));
    }

    #[test]
    fn asks_for_approval_on_the_host_instead_of_reporting_it_unreachable() {
        let mut failure = Failure::transient(
            Reason::ApprovalPending,
            "Approve this device on Mac mini. It shows code K7QM-2XFD.",
        )
        .at(Hop::Server)
        .via(Via::Relay)
        .because("approval_pending");
        failure.verification_code = Some("K7QM-2XFD".into());
        let diagnosis = diagnose(&backoff(failure), Via::Relay).unwrap();
        assert_eq!(diagnosis.headline, "Mac mini is waiting for someone to approve this device");
        assert!(diagnosis.steps.join(" ").contains("t3 auth connect-device approve K7QM-2XFD"));
    }

    #[test]
    fn tells_a_host_that_refused_this_device_to_pair_again() {
        let failure = Failure::from_status(401, &serde_json::json!({"traceId": "trace-1"}));
        let steps = diagnose(&backoff(failure), Via::Direct).unwrap().steps.join(" ");
        assert!(!steps.contains("Make sure T3 Code is running"));
        assert!(steps.to_lowercase().contains("pair"));
    }

    #[test]
    fn does_not_report_hops_as_working_when_the_failure_names_none() {
        let failure = Failure::blocked(
            Reason::Authentication,
            "Your cloud sign-in changed. Sign in again to authorize the environment.",
        );
        assert!(!results(&backoff(failure), Via::Relay).iter().any(|r| r.ends_with(":ok")));
    }

    #[test]
    fn keeps_the_relay_health_status_out_of_a_failure_with_its_own_cause() {
        let failure = Failure::transient(Reason::Network, "Failed to fetch").at(Hop::Server).via(Via::Direct);
        let health = RelayHealth {
            offline: true,
            endpoint_failure: Some("tunnel_down".into()),
            endpoint_status: Some(530),
            tunnel_released: false,
        };
        let diagnosis = present("Mac mini", &backoff(failure), Via::Direct, Some(&health), "1", None).unwrap();
        assert!(!diagnosis.facts.iter().any(|(label, _)| label == "HTTP status"));
        assert!(text("Mac mini", &diagnosis).contains("T3 Code on Mac mini: FAILED"));
    }
}
