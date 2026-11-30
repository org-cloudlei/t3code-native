//! What failed on the way to an environment, in order, and what to try
//! (`presentConnectionDiagnosis` in `connection/diagnosis.ts`). The native client never probes
//! the relay, so a diagnosis comes from the last failed attempt alone.

use super::{Failure, Hop, Reason, SupervisorPhase, SupervisorState};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    Outdated,
    ApprovalPending,
    SignedOut,
}

struct Located {
    hop: Hop,
    cause: Option<Cause>,
    guessed: bool,
}

fn locate(failure: &Failure, relay: bool) -> Located {
    if failure.reason == Reason::Unsupported {
        return Located {
            hop: Hop::Server,
            cause: Some(Cause::Outdated),
            guessed: false,
        };
    }
    if failure.reason == Reason::SignedOut {
        return Located {
            hop: Hop::Relay,
            cause: Some(Cause::SignedOut),
            guessed: false,
        };
    }
    if failure.reason == Reason::ApprovalPending {
        return Located {
            hop: Hop::Server,
            cause: Some(Cause::ApprovalPending),
            guessed: false,
        };
    }
    if let Some(hop) = failure.hop {
        return Located {
            hop,
            cause: None,
            guessed: false,
        };
    }
    let unreachable = matches!(
        failure.reason,
        Reason::Network | Reason::Timeout | Reason::Transport
    );
    Located {
        hop: if unreachable && (failure.relay || relay) {
            Hop::Tunnel
        } else {
            Hop::Server
        },
        cause: None,
        guessed: true,
    }
}

fn unreachable(failure: &Failure) -> bool {
    matches!(
        failure.reason,
        Reason::Network | Reason::Transport | Reason::Timeout
    )
}

fn headline(host: &str, located: &Located, failure: &Failure) -> String {
    match located.cause {
        Some(Cause::ApprovalPending) => {
            return format!("{host} is waiting for someone to approve this device");
        }
        Some(Cause::Outdated) => return format!("{host} runs an older T3 Code"),
        Some(Cause::SignedOut) => return format!("Sign in to T3 Connect to reach {host}"),
        None => {}
    }
    match located.hop {
        Hop::Device => "This device could not prepare the connection".into(),
        Hop::Relay if failure.reason == Reason::Authentication => {
            "T3 Connect did not accept this device's sign-in".into()
        }
        Hop::Relay => "This device can't reach T3 Connect".into(),
        Hop::Tunnel if unreachable(failure) => format!("This device can't reach {host}'s tunnel"),
        Hop::Tunnel => format!("T3 Connect could not reach {host}'s tunnel"),
        Hop::Server
            if matches!(
                failure.reason,
                Reason::Authentication | Reason::Permission
            ) =>
        {
            format!("T3 Code on {host} did not accept this device")
        }
        Hop::Server => format!("T3 Code on {host} did not answer"),
    }
}

fn steps(host: &str, located: &Located, failure: &Failure) -> Vec<String> {
    let check_host =
        format!("On {host}, check Settings > Sharing & access or run `t3 connect status`.");
    match located.cause {
        Some(Cause::ApprovalPending) => {
            return vec![
                format!(
                    "On a device already connected to {host}, open Settings > Sharing & access and approve this device."
                ),
                format!("Or run `t3 auth connect-device approve <code>` on {host}."),
            ];
        }
        Some(Cause::Outdated) => return vec![format!("Update T3 Code on {host}.")],
        Some(Cause::SignedOut) => {
            return vec![
                "T3 Connect sign-in is not available in the native desktop client yet.".into(),
                format!("Add a direct route to {host}, such as its Tailscale address."),
            ];
        }
        None => {}
    }
    match located.hop {
        Hop::Device => vec![
            "Restart T3 Code on this device.".into(),
            format!("If it keeps failing, remove {host} from this device and add it again."),
        ],
        Hop::Relay if failure.reason == Reason::Authentication => {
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
        Hop::Server if failure.reason == Reason::Authentication => vec![format!(
            "This device's sign-in to {host} expired or was revoked. Pair it again with a new pairing link from {host}."
        )],
        Hop::Server => vec![
            format!("Make sure T3 Code is running on {host}."),
            "Retry. If it keeps failing, copy the diagnostics.".into(),
        ],
    }
}

fn help_section(located: &Located, failure: &Failure) -> &'static str {
    match located.cause {
        Some(Cause::Outdated) => return "the-host-runs-an-older-t3-code",
        Some(Cause::ApprovalPending | Cause::SignedOut) => {
            return "sign-in-account-or-link-problems";
        }
        None => {}
    }
    match located.hop {
        Hop::Device => "this-device-cant-reach-t3-connect",
        Hop::Relay if failure.reason == Reason::Authentication => {
            "sign-in-account-or-link-problems"
        }
        Hop::Relay => "this-device-cant-reach-t3-connect",
        Hop::Tunnel if unreachable(failure) => "this-device-cant-reach-t3-connect",
        Hop::Tunnel => "the-hosts-tunnel-is-offline",
        Hop::Server
            if matches!(
                failure.reason,
                Reason::Authentication | Reason::Permission
            ) =>
        {
            "sign-in-account-or-link-problems"
        }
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

/// `presentConnectionDiagnosis`: `None` while nothing has failed.
pub fn present(
    host: &str,
    state: &SupervisorState,
    relay_only: bool,
    client_version: &str,
    server_version: Option<&str>,
) -> Option<Diagnosis> {
    if state.phase == SupervisorPhase::Connected {
        return None;
    }
    let failure = state.last_failure.as_ref()?;
    let located = locate(failure, relay_only);
    let relay_path = matches!(located.hop, Hop::Relay | Hop::Tunnel) || failure.relay || relay_only;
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
    let mut facts = Vec::new();
    let mut add = |label: &str, value: Option<String>| {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            facts.push((label.to_owned(), value));
        }
    };
    let cause = match located.cause {
        Some(Cause::Outdated) => "outdated".to_owned(),
        Some(Cause::ApprovalPending) => "approval_pending".to_owned(),
        Some(Cause::SignedOut) => "signed_out".to_owned(),
        None => failure.reason.as_str().to_owned(),
    };
    add("Cause", Some(cause));
    add("HTTP status", failure.http_status.map(|s| s.to_string()));
    add(
        "Attempts",
        (state.attempt > 0).then(|| state.attempt.to_string()),
    );
    add("Next retry", state.retry_at.map(iso));
    add(
        "Route",
        Some(if relay_path { "T3 Connect" } else { "Direct" }.to_owned()),
    );
    add("App version", Some(client_version.to_owned()));
    add("Host version", server_version.map(str::to_owned));
    add("Error", Some(failure.detail.clone()));
    add("Trace ID", failure.trace_id.clone());
    Some(Diagnosis {
        headline: headline(host, &located, failure),
        hops,
        steps: steps(host, &located, failure),
        facts,
        more_info_url: relay_path.then(|| {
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
    use super::*;

    fn state(failure: Failure) -> SupervisorState {
        SupervisorState {
            phase: SupervisorPhase::Backoff,
            attempt: 3,
            last_failure: Some(failure),
            retry_at: Some(0),
            ..Default::default()
        }
    }

    #[test]
    fn an_unanswered_direct_route_names_the_server() {
        let failure = Failure::transient(Reason::Network, "connection refused").at(Hop::Server);
        let diagnosis = present("Box", &state(failure), false, "1.0.0", None).unwrap();
        assert_eq!(diagnosis.headline, "T3 Code on Box did not answer");
        assert_eq!(diagnosis.hops.len(), 2);
        assert_eq!(diagnosis.hops[0].2, HopResult::Ok);
        assert_eq!(diagnosis.hops[1].2, HopResult::Failed);
        assert!(diagnosis.more_info_url.is_none());
        assert!(diagnosis.facts.iter().any(|(l, v)| l == "Attempts" && v == "3"));
        assert!(text("Box", &diagnosis).contains("T3 Code on Box: FAILED"));
    }

    #[test]
    fn a_revoked_credential_asks_to_pair_again() {
        let failure = Failure::from_status(401, &serde_json::Value::Null);
        let diagnosis = present("Box", &state(failure), false, "1.0.0", Some("0.9.0")).unwrap();
        assert_eq!(diagnosis.headline, "T3 Code on Box did not accept this device");
        assert!(diagnosis.steps[0].contains("Pair it again"));
        assert!(diagnosis.facts.iter().any(|(l, v)| l == "HTTP status" && v == "401"));
    }

    #[test]
    fn approval_and_sign_in_have_their_own_headlines() {
        let pending = Failure::transient(Reason::ApprovalPending, "wait");
        assert_eq!(
            present("Box", &state(pending), false, "1", None).unwrap().headline,
            "Box is waiting for someone to approve this device"
        );
        let signed_out = Failure::blocked(Reason::SignedOut, "sign in");
        let diagnosis = present("Box", &state(signed_out), true, "1", None).unwrap();
        assert_eq!(diagnosis.hops.len(), 4);
        assert_eq!(diagnosis.hops[1].2, HopResult::Failed);
        assert!(diagnosis.more_info_url.is_some());
    }
}
