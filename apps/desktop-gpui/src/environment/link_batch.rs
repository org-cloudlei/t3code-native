//! Linking several machines at once, linking back, and linking through another environment's
//! link (`linkBatch.ts`, `state/peerLinks.ts`' `linkThroughRoutes`). Each pairing code is minted
//! on its machine with this client's own session there and handed straight to the linking
//! environment; none is kept, shown or logged.

use super::EnvId;
use crate::i18n::{t, t_with};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// `LINK_BATCH_CONCURRENCY`: a fleet is not signed in to all at the same moment.
const CONCURRENCY: usize = 4;

/// A machine a batch can link to.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchMachine {
    /// Where this client reaches it, for minting its code.
    pub env: EnvId,
    /// Its own environment id, which the link expects to answer.
    pub id: String,
    pub label: String,
    pub connected: bool,
    pub linked: bool,
    /// Addresses another machine can reach it at, most preferred first.
    pub urls: Vec<String>,
}

/// `LinkBatchBlock`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    LinksUnknown,
    Linked,
    NotConnected,
    NoAccess,
    NoAddress,
}

/// `LinkListState`: whether the linking environment's own links are known yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListState {
    Loading,
    Failed,
    Loaded,
}

/// `linkBatchCandidates`: until the links load no machine's `linked` is known, and linking one
/// that is already linked would replace its working token, so none is offered.
pub fn candidates(machines: &[BatchMachine], writable: &HashSet<EnvId>, links: ListState) -> Vec<(BatchMachine, Option<Block>)> {
    machines
        .iter()
        .map(|machine| {
            let blocked = if links != ListState::Loaded {
                Some(Block::LinksUnknown)
            } else if machine.linked {
                Some(Block::Linked)
            } else if !machine.connected {
                Some(Block::NotConnected)
            } else if !writable.contains(&machine.env) {
                Some(Block::NoAccess)
            } else if machine.urls.is_empty() {
                Some(Block::NoAddress)
            } else {
                None
            };
            (machine.clone(), blocked)
        })
        .collect()
}

/// `linkBatchBlockLabel`.
pub fn block_label(block: Block) -> String {
    t(match block {
        Block::LinksUnknown => "Not known yet whether it is linked",
        Block::Linked => "Already linked",
        Block::NotConnected => "This app is not connected to it",
        Block::NoAccess => "Your session there cannot create pairing codes",
        Block::NoAddress => "No address another machine can reach",
    })
}

/// `LinkBackBlock`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackBlock {
    TargetLinksOff,
    TargetNoAccess,
    SourceNoAccess,
    SourceNoAddress,
}

/// `LinkBackOffer`: hidden where the user would not expect it; blocked between two of the
/// user's own connected environments, with one line on what is in the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackOffer {
    Offered,
    Blocked(BackBlock),
    Hidden,
}

pub struct BackTarget<'a> {
    pub connected: bool,
    pub offers_links: bool,
    pub writable: bool,
    /// Its own links: none until they are known.
    pub links: Option<&'a [Value]>,
}

pub struct BackSource<'a> {
    pub id: &'a str,
    pub connected: bool,
    pub writable: bool,
    pub urls: &'a [String],
}

/// `linkBackOffer`: whether linking the source to the target can also link the target back with
/// no pasted code, as an ordinary link made on the target with a code minted on the source.
pub fn link_back_offer(target: Option<BackTarget>, source: BackSource) -> BackOffer {
    let Some(target) = target.filter(|t| t.connected && source.connected) else {
        return BackOffer::Hidden;
    };
    if !target.offers_links {
        return BackOffer::Blocked(BackBlock::TargetLinksOff);
    }
    if !target.writable {
        return BackOffer::Blocked(BackBlock::TargetNoAccess);
    }
    if !source.writable {
        return BackOffer::Blocked(BackBlock::SourceNoAccess);
    }
    if source.urls.is_empty() {
        return BackOffer::Blocked(BackBlock::SourceNoAddress);
    }
    // Unknown or already there: offering it could replace a working token.
    let Some(links) = target.links else {
        return BackOffer::Hidden;
    };
    let linked = links.iter().any(|link| {
        link.get("environmentId").and_then(Value::as_str) == Some(source.id)
            && link.get("status").and_then(Value::as_str) != Some("expired")
    });
    if linked { BackOffer::Hidden } else { BackOffer::Offered }
}

/// `linkBackBlockLabel`.
pub fn back_block_label(block: BackBlock, source: &str, target: &str) -> String {
    let names = [("source", source), ("target", target)];
    match block {
        BackBlock::TargetLinksOff => t_with("{target} cannot link back: Linked environments is off there.", &names),
        BackBlock::TargetNoAccess => t_with("{target} cannot link back: your session there cannot create links.", &names),
        BackBlock::SourceNoAccess => t_with(
            "{target} cannot link back: your session on {source} cannot create pairing codes.",
            &names,
        ),
        BackBlock::SourceNoAddress => t_with(
            "{target} cannot link back: this app has no address for {source} it can reach.",
            &names,
        ),
    }
}

/// `LinkBatchFailure`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unreachable,
    CodeRefused,
    WrongEnvironment,
    NoCode,
    Other,
}

/// `LinkAttemptOutcome`.
#[derive(Clone, Debug, PartialEq)]
pub enum Attempt {
    Linked,
    Failed { failure: Failure, detail: Option<String> },
}

/// `LinkBatchOutcome`: `back` is set when the link back was asked for; it never changes how
/// the link itself went.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Linked { back: Option<Attempt> },
    Failed { failure: Failure, detail: Option<String> },
}

impl From<Attempt> for Outcome {
    fn from(attempt: Attempt) -> Self {
        match attempt {
            Attempt::Linked => Outcome::Linked { back: None },
            Attempt::Failed { failure, detail } => Outcome::Failed { failure, detail },
        }
    }
}

/// `linkBatchFailureLabel`.
pub fn failure_label(failure: Failure) -> String {
    t(match failure {
        Failure::Unreachable => "Unreachable",
        Failure::CodeRefused => "Pairing code refused",
        Failure::WrongEnvironment => "Another environment answered",
        Failure::NoCode => "Could not get a pairing code there",
        Failure::Other => "Could not link",
    })
}

/// `linkFailure`: only the linking environment's own `PeerLinkError` passes its message
/// through; anything else may carry the request, and with it the pairing code.
fn link_failure(error: &str) -> Attempt {
    let Some(error) = crate::model::vcs::failure_error(error).filter(|e| e.get("_tag").and_then(Value::as_str) == Some("PeerLinkError")) else {
        return Attempt::Failed { failure: Failure::Other, detail: None };
    };
    let Some(message) = error.get("message").and_then(Value::as_str) else {
        return Attempt::Failed { failure: Failure::Other, detail: None };
    };
    // `peerLinkFailureKind`.
    let failure = if error.get("answeredAs").is_some() {
        Failure::WrongEnvironment
    } else {
        match error.get("reason").and_then(Value::as_str) {
            Some("unreachable" | "not_a_t3_environment") => Failure::Unreachable,
            Some("pairing_rejected") => Failure::CodeRefused,
            _ => Failure::Other,
        }
    };
    Attempt::Failed { failure, detail: Some(message.to_owned()) }
}

/// `linkWithMintedCode`: a one-use code minted on `machine`, handed to `link` with the addresses
/// this client has for it. The code stays in this call.
pub async fn link_with_minted_code<M, L>(machine: &BatchMachine, access: &str, mint: &M, link: &L) -> Attempt
where
    M: AsyncFn(&EnvId, &str) -> Option<String>,
    L: AsyncFn(Value) -> Result<Value, String>,
{
    let Some((url, alternate)) = machine.urls.split_first() else {
        return Attempt::Failed { failure: Failure::Unreachable, detail: None };
    };
    let Some(code) = mint(&machine.env, access).await else {
        return Attempt::Failed { failure: Failure::NoCode, detail: None };
    };
    let mut input = json!({
        "url": url,
        "expectedEnvironmentId": machine.id,
        "expectedLabel": machine.label,
        "pairingCode": code,
        "access": access,
    });
    if !alternate.is_empty() {
        input["alternateUrls"] = json!(alternate);
    }
    match link(input).await {
        Ok(_) => Attempt::Linked,
        Err(error) => link_failure(&error),
    }
}

/// The link back: each of `targets`, once linked, links to `source` on its own side.
pub struct Back<'a, L> {
    pub source: &'a BatchMachine,
    pub targets: HashSet<EnvId>,
    /// Creates the link on the machine named.
    pub link: L,
}

/// `runLinkBatch`: a failure stops only its own machine. `refresh_links` runs once at the end:
/// listing probes every linked machine, so `link` must not refresh.
pub async fn run<M, L, B, R, O>(
    machines: &[BatchMachine],
    access: &str,
    mint: M,
    link: L,
    back: Option<Back<'_, B>>,
    refresh_links: R,
    on_outcome: O,
) -> HashMap<EnvId, Outcome>
where
    M: AsyncFn(&EnvId, &str) -> Option<String>,
    L: AsyncFn(Value) -> Result<Value, String>,
    B: AsyncFn(&EnvId, Value) -> Result<Value, String>,
    R: FnOnce(),
    O: Fn(&EnvId, &Outcome),
{
    let queue = std::sync::Mutex::new(machines.iter().collect::<std::collections::VecDeque<_>>());
    let outcomes = std::sync::Mutex::new(HashMap::new());
    let link_one = async |machine: &BatchMachine| -> Outcome {
        let outcome = link_with_minted_code(machine, access, &mint, &link).await;
        let Some(back) = back.as_ref().filter(|b| b.targets.contains(&machine.env) && outcome == Attempt::Linked) else {
            return outcome.into();
        };
        let reverse = async |input: Value| (back.link)(&machine.env, input).await;
        Outcome::Linked {
            back: Some(link_with_minted_code(back.source, access, &mint, &reverse).await),
        }
    };
    let worker = async || {
        loop {
            let Some(machine) = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front() else {
                return;
            };
            let outcome = link_one(machine).await;
            on_outcome(&machine.env, &outcome);
            outcomes.lock().unwrap_or_else(|e| e.into_inner()).insert(machine.env.clone(), outcome);
        }
    };
    futures_util::future::join_all((0..CONCURRENCY).map(|_| worker())).await;
    let outcomes = outcomes.into_inner().unwrap_or_else(|e| e.into_inner());
    if outcomes.values().any(|o| matches!(o, Outcome::Linked { .. })) {
        refresh_links();
    }
    outcomes
}

/// `linkBatchSummary`: how many linked, and the machines a retry would run again.
pub fn summary(outcomes: &HashMap<EnvId, Outcome>) -> (usize, Vec<EnvId>) {
    let failed: Vec<EnvId> = outcomes
        .iter()
        .filter(|(_, o)| matches!(o, Outcome::Failed { .. }))
        .map(|(env, _)| env.clone())
        .collect();
    (outcomes.len() - failed.len(), failed)
}

/// `EXPIRY_WARNING_DAYS`.
const EXPIRY_WARNING_DAYS: i64 = 5;

/// `PeerLinkHealth`.
#[derive(Clone, Debug, PartialEq)]
pub enum Health {
    Expired,
    Unreachable(Option<String>),
    Failing(String),
    Reachable { expires_in_days: Option<i64> },
}

fn millis(iso: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso?).ok().map(|at| at.timestamp_millis())
}

/// `peerLinkHealth`.
pub fn health(link: &Value, now_ms: i64) -> Health {
    let status = link.get("status").and_then(Value::as_str);
    let expires = millis(link.get("expiresAt").and_then(Value::as_str));
    let last_error = link.get("lastError").and_then(Value::as_str).map(str::to_owned);
    if status == Some("expired") || expires.is_some_and(|at| at <= now_ms) {
        return Health::Expired;
    }
    if status == Some("unreachable") {
        return Health::Unreachable(last_error);
    }
    if let Some(error) = last_error {
        return Health::Failing(error);
    }
    let days = expires.map(|at| ((at - now_ms) as f64 / 86_400_000.).ceil() as i64);
    Health::Reachable {
        expires_in_days: days.filter(|d| *d <= EXPIRY_WARNING_DAYS),
    }
}

/// `LinkThroughRoute`: a machine the source can link to through another environment's
/// full-access link, which gets the pairing code from it.
#[derive(Clone, Debug, PartialEq)]
pub struct ThroughRoute {
    pub via: EnvId,
    pub environment_id: String,
    pub label: String,
    pub urls: Vec<String>,
}

/// `linkThroughRoutes`: the first reachable full-access link to each machine, by its id.
pub fn link_through_routes(source_id: &str, source: &EnvId, hosts: &[(EnvId, &[Value])], now_ms: i64) -> Vec<ThroughRoute> {
    let mut routes: Vec<ThroughRoute> = Vec::new();
    for (host, links) in hosts {
        if host == source {
            continue;
        }
        for link in links.iter() {
            let id = link.get("environmentId").and_then(Value::as_str).unwrap_or_default();
            let reachable = matches!(health(link, now_ms), Health::Reachable { .. });
            if id.is_empty()
                || id == source_id
                || link.get("access").and_then(Value::as_str) != Some("full-access")
                || routes.iter().any(|r| r.environment_id == id)
                || !reachable
            {
                continue;
            }
            routes.push(ThroughRoute {
                via: host.clone(),
                environment_id: id.to_owned(),
                label: link.get("label").and_then(Value::as_str).unwrap_or_default().to_owned(),
                urls: link
                    .get("urls")
                    .and_then(Value::as_array)
                    .map(|urls| urls.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                    .unwrap_or_default(),
            });
        }
    }
    routes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::future::Future;

    fn machine(name: &str) -> BatchMachine {
        BatchMachine {
            env: EnvId::new(&format!("environment-{name}")),
            id: format!("environment-{name}"),
            label: name.into(),
            connected: true,
            linked: false,
            urls: vec![format!("https://{name}.example.ts.net"), "http://100.64.0.1:3773".into()],
        }
    }

    fn id(name: &str) -> EnvId {
        EnvId::new(&format!("environment-{name}"))
    }

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
    }

    fn peer_error(reason: &str, message: &str, answered_as: Option<&str>) -> String {
        let mut error = json!({"_tag": "PeerLinkError", "reason": reason, "message": message});
        if let Some(name) = answered_as {
            error["answeredAs"] = json!(name);
        }
        format!("rpc failure: {}", json!({"_tag": "Fail", "error": error}))
    }

    #[test]
    fn offers_only_machines_the_client_can_mint_a_code_on_and_has_an_address_for() {
        let mut linked = machine("linked");
        linked.linked = true;
        linked.connected = false;
        let mut offline = machine("offline");
        offline.connected = false;
        let mut loopback = machine("loopback");
        loopback.urls.clear();
        let machines = vec![machine("ready"), linked, offline, machine("viewer"), loopback];
        let writable: HashSet<EnvId> = ["ready", "linked", "offline", "loopback"].map(id).into_iter().collect();
        let blocked: Vec<_> = candidates(&machines, &writable, ListState::Loaded)
            .into_iter()
            .map(|(m, b)| (m.label, b))
            .collect();
        assert_eq!(
            blocked,
            [
                ("ready".to_owned(), None),
                ("linked".to_owned(), Some(Block::Linked)),
                ("offline".to_owned(), Some(Block::NotConnected)),
                ("viewer".to_owned(), Some(Block::NoAccess)),
                ("loopback".to_owned(), Some(Block::NoAddress)),
            ]
        );
        for state in [ListState::Loading, ListState::Failed] {
            assert!(candidates(&machines, &writable, state).iter().all(|(_, b)| *b == Some(Block::LinksUnknown)));
        }
    }

    #[test]
    fn links_each_machine_with_its_own_code_reports_each_failure_and_retries_only_those() {
        let machines: Vec<_> = ["a", "b", "c", "d", "e"].map(machine).into();
        let linked = RefCell::new(Vec::new());
        let seen = RefCell::new(Vec::new());
        let outcomes = block_on(run(
            &machines,
            "auto",
            async |env: &EnvId, _: &str| (env != &id("e")).then(|| format!("code-for-{env}")),
            async |input: Value| {
                linked.borrow_mut().push(input.clone());
                match input["expectedLabel"].as_str() {
                    Some("b") => Err(peer_error("pairing_rejected", "The peer refused the sign-in.", None)),
                    Some("c") => Err(peer_error("unreachable", "c did not answer.", None)),
                    Some("d") => Err(peer_error("unreachable", "d answered as another environment, Impostor.", Some("Impostor"))),
                    _ => Ok(Value::Null),
                }
            },
            None::<Back<'_, fn(&EnvId, Value) -> std::future::Ready<Result<Value, String>>>>,
            || {},
            |env: &EnvId, _: &Outcome| seen.borrow_mut().push(env.clone()),
        ));
        assert_eq!(
            linked.borrow()[0],
            json!({
                "url": "https://a.example.ts.net",
                "alternateUrls": ["http://100.64.0.1:3773"],
                "expectedEnvironmentId": "environment-a",
                "expectedLabel": "a",
                "pairingCode": "code-for-environment-a",
                "access": "auto",
            })
        );
        assert_eq!(linked.borrow().len(), 4, "a machine with no code is never linked");
        let failed = |failure, detail: Option<&str>| Outcome::Failed { failure, detail: detail.map(str::to_owned) };
        assert_eq!(outcomes[&id("a")], Outcome::Linked { back: None });
        assert_eq!(outcomes[&id("b")], failed(Failure::CodeRefused, Some("The peer refused the sign-in.")));
        assert_eq!(outcomes[&id("c")], failed(Failure::Unreachable, Some("c did not answer.")));
        assert_eq!(
            outcomes[&id("d")],
            failed(Failure::WrongEnvironment, Some("d answered as another environment, Impostor."))
        );
        assert_eq!(outcomes[&id("e")], failed(Failure::NoCode, None));
        assert_eq!(seen.borrow().len(), 5);
        let (count, mut retry) = summary(&outcomes);
        retry.sort();
        assert_eq!((count, retry), (1, vec![id("b"), id("c"), id("d"), id("e")]));
    }

    #[test]
    fn never_shows_a_failure_that_may_carry_the_request_and_its_pairing_code() {
        let outcomes = block_on(run(
            &[machine("a")],
            "auto",
            async |_: &EnvId, _: &str| Some("secret-code".to_owned()),
            async |input: Value| Err(format!("request failed: {input}")),
            None::<Back<'_, fn(&EnvId, Value) -> std::future::Ready<Result<Value, String>>>>,
            || {},
            |_: &EnvId, _: &Outcome| {},
        ));
        assert_eq!(outcomes[&id("a")], Outcome::Failed { failure: Failure::Other, detail: None });
    }

    #[test]
    fn opens_at_most_four_pairings_at_once_and_refreshes_once_after_the_last_link() {
        let (open, most, refreshed) = (Cell::new(0), Cell::new(0), Cell::new(0));
        let machines: Vec<_> = (0..10).map(|i| machine(&format!("vm-{i}"))).collect();
        block_on(run(
            &machines,
            "auto",
            async |_: &EnvId, _: &str| {
                open.set(open.get() + 1);
                most.set(most.get().max(open.get()));
                Some("code".to_owned())
            },
            async |_: Value| {
                tokio::task::yield_now().await;
                open.set(open.get() - 1);
                Ok(Value::Null)
            },
            None::<Back<'_, fn(&EnvId, Value) -> std::future::Ready<Result<Value, String>>>>,
            || refreshed.set(refreshed.get() + 1),
            |_: &EnvId, _: &Outcome| {},
        ));
        assert_eq!(most.get(), 4);
        assert_eq!(refreshed.get(), 1);
        // A batch that linked nothing changed no list.
        block_on(run(
            &machines[..2],
            "auto",
            async |_: &EnvId, _: &str| Some("code".to_owned()),
            async |_: Value| Err("refused".to_owned()),
            None::<Back<'_, fn(&EnvId, Value) -> std::future::Ready<Result<Value, String>>>>,
            || refreshed.set(refreshed.get() + 1),
            |_: &EnvId, _: &Outcome| {},
        ));
        assert_eq!(refreshed.get(), 1);
    }

    #[test]
    fn the_link_back_is_offered_only_when_no_code_needs_pasting() {
        let urls = vec!["https://source.example.ts.net".to_owned()];
        let links = |id: &str, status: &str| vec![json!({"environmentId": id, "status": status})];
        let none: Vec<Value> = Vec::new();
        let offer = |connected: bool, offers_links: bool, writable: bool, links: Option<&[Value]>, source_writable: bool, urls: &[String]| {
            link_back_offer(
                Some(BackTarget { connected, offers_links, writable, links }),
                BackSource { id: "environment-source", connected: true, writable: source_writable, urls },
            )
        };
        assert_eq!(offer(true, true, true, Some(&none), true, &urls), BackOffer::Offered);
        let expired = links("environment-source", "expired");
        assert_eq!(offer(true, true, true, Some(&expired), true, &urls), BackOffer::Offered, "renews it");
        for hidden in [
            offer(false, true, true, Some(&none), true, &urls),
            offer(true, true, true, None, true, &urls),
            offer(true, true, true, Some(&links("environment-source", "reachable")), true, &urls),
            offer(true, true, true, Some(&links("environment-source", "unreachable")), true, &urls),
        ] {
            assert_eq!(hidden, BackOffer::Hidden);
        }
        assert_eq!(
            link_back_offer(None, BackSource { id: "x", connected: true, writable: true, urls: &urls }),
            BackOffer::Hidden
        );
        assert_eq!(offer(true, false, true, Some(&none), true, &urls), BackOffer::Blocked(BackBlock::TargetLinksOff));
        assert_eq!(offer(true, true, false, Some(&none), true, &urls), BackOffer::Blocked(BackBlock::TargetNoAccess));
        assert_eq!(offer(true, true, true, Some(&none), false, &urls), BackOffer::Blocked(BackBlock::SourceNoAccess));
        assert_eq!(offer(true, true, true, Some(&none), true, &[]), BackOffer::Blocked(BackBlock::SourceNoAddress));
        assert_eq!(
            back_block_label(BackBlock::SourceNoAddress, "Mac", "Box"),
            "Box cannot link back: this app has no address for Mac it can reach."
        );
    }

    #[test]
    fn links_back_from_each_eligible_machine_and_a_reverse_failure_keeps_the_forward_link() {
        let source = machine("source");
        let reverse = RefCell::new(Vec::new());
        let minted = RefCell::new(Vec::new());
        let back = Back {
            source: &source,
            targets: ["a", "b", "d"].map(id).into_iter().collect(),
            link: async |env: &EnvId, input: Value| {
                reverse.borrow_mut().push((env.clone(), input));
                if env == &id("b") {
                    Err(peer_error("unreachable", "source did not answer.", None))
                } else {
                    Ok(Value::Null)
                }
            },
        };
        let outcomes = block_on(run(
            &["a", "b", "c", "d"].map(machine),
            "full-access",
            async |env: &EnvId, _: &str| {
                minted.borrow_mut().push(env.clone());
                Some(format!("code-for-{env}"))
            },
            async |input: Value| if input["expectedLabel"] == "d" { Err("refused".into()) } else { Ok(Value::Null) },
            Some(back),
            || {},
            |_: &EnvId, _: &Outcome| {},
        ));
        assert_eq!(outcomes[&id("a")], Outcome::Linked { back: Some(Attempt::Linked) });
        assert_eq!(
            outcomes[&id("b")],
            Outcome::Linked {
                back: Some(Attempt::Failed { failure: Failure::Unreachable, detail: Some("source did not answer.".into()) })
            }
        );
        assert_eq!(outcomes[&id("c")], Outcome::Linked { back: None }, "not eligible, so not attempted");
        assert_eq!(outcomes[&id("d")], Outcome::Failed { failure: Failure::Other, detail: None });
        let first = reverse.borrow()[0].clone();
        assert_eq!(first.0, id("a"));
        assert_eq!(first.1["expectedEnvironmentId"], "environment-source");
        assert_eq!(first.1["pairingCode"], "code-for-environment-source");
        assert_eq!(minted.borrow().iter().filter(|e| **e == id("source")).count(), 2);
        assert_eq!(summary(&outcomes).0, 3);
    }

    #[test]
    fn full_access_links_elsewhere_are_routes_to_their_machines() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z").unwrap().timestamp_millis();
        let link = |id: &str, access: &str, status: &str| {
            json!({"environmentId": id, "label": id.to_uppercase(), "access": access, "status": status,
                "expiresAt": "2027-06-01T00:00:00Z", "urls": [format!("https://{id}.ts.net")]})
        };
        let box_links = vec![link("vps", "full-access", "reachable"), link("pi", "auto", "reachable"), link("me", "full-access", "reachable")];
        let mac_links = vec![link("vps", "full-access", "reachable"), link("nas", "full-access", "expired")];
        let routes = link_through_routes(
            "me",
            &EnvId::new("me"),
            &[(EnvId::new("box"), &box_links), (EnvId::new("mac"), &mac_links)],
            now,
        );
        assert_eq!(
            routes,
            [ThroughRoute {
                via: EnvId::new("box"),
                environment_id: "vps".into(),
                label: "VPS".into(),
                urls: vec!["https://vps.ts.net".into()],
            }]
        );
    }
}
