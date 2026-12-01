//! Which saved route an attempt connects over (`connectOverRoutes` and `preflightRoute` in
//! `connection/driver.ts`) and when a connected environment moves to a better route
//! (`checkBetterRoutes` in `connection/supervisor.ts`).
//!
//! Every direct route's public descriptor is checked at once; routes that answer within a
//! shared head start connect in the saved order, and the rest are tried as they answer, so a
//! LAN the device has left does not hold up T3 Connect.

use super::catalog::SavedRoute;
use super::routes::usable_routes;
use super::{Failure, Hop, Reason};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::Instant;

pub const ROUTE_CHECK_TIMEOUT: Duration = Duration::from_millis(2_500);
const ROUTE_CHECK_HEAD_START: Duration = Duration::from_millis(500);
/// `BETTER_ROUTE_CHECK_INTERVAL_MS`.
pub const BETTER_ROUTE_CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// `SILENT_ROUTE_BACKOFF_MAX_MS`: a route that keeps failing is checked half as often each time.
const SILENT_ROUTE_BACKOFF_MAX: Duration = Duration::from_secs(1_800);
/// `BETTER_ROUTE_COOLDOWN_MS`: a better route that answered but failed to connect waits this
/// long, so a flaky LAN cannot bounce the connection.
pub const BETTER_ROUTE_COOLDOWN: Duration = Duration::from_secs(300);

/// `RouteCheck`: whether the route's address answered as the environment, without credentials.
#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    /// It answered; the descriptor it sent, for the connect to reuse.
    Answered(serde_json::Value),
    Silent,
    /// Not a direct address (T3 Connect, SSH): nothing to ask before connecting.
    Unchecked,
}

/// `RoutePreflight`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preflight {
    Ready,
    Refused,
    Unprepared,
    Silent,
    Unchecked,
}

pub type CheckFn = Box<dyn Fn(SavedRoute) -> BoxFuture<'static, Check> + Send + Sync>;

pub struct Connected<T> {
    pub value: T,
    pub route_id: String,
    /// Routes whose host refused this device's credential before another route connected.
    pub refused: Vec<String>,
}

/// `connectOverRoutes`: tries the usable routes as the checks allow; `attempt` connects one,
/// given the descriptor its check read.
pub async fn connect_over_routes<'a, T>(
    label: &str,
    routes: &[SavedRoute],
    check: &CheckFn,
    mut attempt: impl FnMut(SavedRoute, Option<serde_json::Value>) -> BoxFuture<'a, Result<T, Failure>>,
) -> Result<Connected<T>, Box<(Failure, Vec<String>)>> {
    let routes = usable_routes(routes);
    let mut checks: Vec<Option<tokio::task::JoinHandle<Check>>> = if routes.len() == 1 {
        vec![None]
    } else {
        routes.iter().map(|route| Some(tokio::spawn(check(route.clone())))).collect()
    };
    let head_start = Instant::now() + ROUTE_CHECK_HEAD_START;
    let mut transient: Option<Failure> = None;
    let mut first_transient: Option<Failure> = None;
    let mut blocked: Option<Failure> = None;
    let mut relay_refused: Option<Failure> = None;
    let mut refused: Vec<String> = Vec::new();
    macro_rules! try_route {
        ($route:expr, $checked:expr) => {{
            let route: &SavedRoute = $route;
            match attempt(route.clone(), $checked).await {
                Ok(value) => {
                    return Ok(Connected {
                        value,
                        route_id: route.id().to_owned(),
                        refused,
                    });
                }
                Err(failure) => {
                    if failure.is_host_credential_refusal() {
                        refused.push(route.id().to_owned());
                    }
                    // An incompatible server is the same server on every route.
                    if failure.reason == Reason::Unsupported {
                        return Err(Box::new((failure, refused)));
                    }
                    if !failure.blocked {
                        transient.get_or_insert(failure.clone());
                        first_transient.get_or_insert(failure);
                    } else if matches!(failure.hop, Some(Hop::Relay | Hop::Tunnel)) {
                        // A T3 Connect refusal cannot explain why a direct route failed.
                        relay_refused.get_or_insert(failure);
                    } else {
                        blocked.get_or_insert(failure);
                    }
                }
            }
        }};
    }
    let mut silent: Vec<usize> = Vec::new();
    for (index, route) in routes.iter().enumerate() {
        let raced = match checks[index].as_mut() {
            None => Some(Check::Unchecked),
            Some(handle) => tokio::select! {
                result = handle => Some(result.unwrap_or(Check::Silent)),
                _ = tokio::time::sleep_until(head_start) => None,
            },
        };
        let Some(result) = raced else {
            silent.push(index);
            continue;
        };
        checks[index] = None;
        match result {
            Check::Silent => silent.push(index),
            Check::Answered(descriptor) => try_route!(route, Some(descriptor)),
            Check::Unchecked => try_route!(route, None),
        }
    }
    // A check that already said silent answers at once here.
    let mut pending: FuturesUnordered<_> = silent
        .iter()
        .map(|&index| {
            let handle = checks[index].take();
            async move {
                let result = match handle {
                    Some(handle) => handle.await.unwrap_or(Check::Silent),
                    None => Check::Silent,
                };
                (index, result)
            }
        })
        .collect();
    let mut still_silent: Vec<usize> = Vec::new();
    while let Some((index, result)) = pending.next().await {
        match result {
            Check::Silent => still_silent.push(index),
            Check::Answered(descriptor) => try_route!(&routes[index], Some(descriptor)),
            Check::Unchecked => try_route!(&routes[index], None),
        }
    }
    still_silent.sort_unstable();
    for index in still_silent {
        // A route still silent after its whole check can hold the attempt open far longer than
        // the check did. Once another route failed in a way that retries, the retry reaches it
        // sooner than waiting here would.
        if transient.is_some() {
            break;
        }
        try_route!(&routes[index], None);
        // A route that never answered cannot explain why a host that answered refused.
        if blocked.is_some() || relay_refused.is_some() {
            transient = None;
        }
    }
    let failure = transient
        .or(blocked)
        .or(first_transient)
        .or(relay_refused)
        .unwrap_or_else(|| {
            Failure::transient(
                Reason::EndpointUnavailable,
                format!("{label} did not answer on any saved route."),
            )
        });
    Err(Box::new((failure, refused)))
}

/// `preflightRoute`: a route that answered its check and could be authorized. `prepare` runs
/// only for a route that answered.
pub async fn preflight(check: &Check, prepare: impl Future<Output = Result<(), Failure>>) -> Preflight {
    match check {
        Check::Silent => Preflight::Silent,
        Check::Unchecked => Preflight::Unchecked,
        Check::Answered(_) => match prepare.await {
            Ok(()) => Preflight::Ready,
            Err(failure) if failure.is_host_credential_refusal() => Preflight::Refused,
            Err(_) => Preflight::Unprepared,
        },
    }
}

/// When each better route may be checked again: `silent` after it did not answer (doubling,
/// as `backOffSilentRoute` does), `cooldown` after it answered but failed to connect.
#[derive(Default)]
pub struct RouteSchedule {
    silent: HashMap<String, (u32, Instant)>,
    cooldown: HashMap<String, Instant>,
}

impl RouteSchedule {
    pub fn due(&self, route_id: &str, now: Instant) -> bool {
        self.silent.get(route_id).is_none_or(|(_, until)| *until <= now)
            && self.cooldown.get(route_id).is_none_or(|until| *until <= now)
    }

    pub fn record(&mut self, route_id: &str, result: Preflight, now: Instant) {
        if result == Preflight::Silent {
            let failures = self.silent.get(route_id).map_or(0, |(n, _)| *n) + 1;
            let delay = BETTER_ROUTE_CHECK_INTERVAL
                .saturating_mul(2u32.saturating_pow(failures.min(16)))
                .min(SILENT_ROUTE_BACKOFF_MAX);
            self.silent.insert(route_id.to_owned(), (failures, now + delay));
        } else {
            self.silent.remove(route_id);
        }
    }

    pub fn cool_down(&mut self, route_id: &str, now: Instant) {
        self.cooldown.insert(route_id.to_owned(), now + BETTER_ROUTE_COOLDOWN);
    }

    /// `forgetSilentRoutes`: after a network change a dead route may answer again.
    pub fn forget_silent(&mut self) {
        self.silent.clear();
    }
}

/// The routes ahead of the one in use that are due a check.
pub fn better_routes(routes: &[SavedRoute], active: &str, schedule: &RouteSchedule, now: Instant) -> Vec<SavedRoute> {
    let routes = usable_routes(routes);
    let Some(current) = routes.iter().position(|r| r.id() == active) else {
        return Vec::new();
    };
    routes[..current]
        .iter()
        .filter(|route| schedule.due(route.id(), now))
        .cloned()
        .collect()
}

/// `attemptEntry`: the routes with the preferred one first, for a switch to a better route.
pub fn preferring(routes: &[SavedRoute], preferred: Option<&str>) -> Vec<SavedRoute> {
    let mut routes = routes.to_vec();
    if let Some(index) = preferred.and_then(|id| routes.iter().position(|r| r.id() == id)) {
        let route = routes.remove(index);
        routes.insert(0, route);
    }
    routes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn direct(id: &str, url: &str) -> SavedRoute {
        SavedRoute::bearer(id.into(), url.into(), url.replacen("http", "ws", 1), "t".into())
    }

    fn checker(answers: HashMap<&'static str, (u64, bool)>) -> CheckFn {
        let answers: HashMap<String, (u64, bool)> =
            answers.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        Box::new(move |route: SavedRoute| {
            let answer = answers.get(route.id()).copied();
            Box::pin(async move {
                match answer {
                    None => Check::Unchecked,
                    Some((ms, answered)) => {
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                        if answered {
                            Check::Answered(serde_json::json!({}))
                        } else {
                            Check::Silent
                        }
                    }
                }
            })
        })
    }

    #[tokio::test]
    async fn a_lan_the_device_left_does_not_hold_up_t3_connect() {
        let routes = vec![direct("lan", "http://192.168.1.10:3773/"), SavedRoute::Relay];
        let check = checker(HashMap::from([("lan", (1_500, false))]));
        let tried = Arc::new(Mutex::new(Vec::new()));
        let log = tried.clone();
        let started = Instant::now();
        let connected = connect_over_routes("Desk", &routes, &check, |route, _| {
            log.lock().unwrap().push(route.id().to_owned());
            Box::pin(async { Ok(()) })
        })
        .await
        .unwrap();
        assert_eq!(connected.route_id, "relay");
        assert_eq!(*tried.lock().unwrap(), vec!["relay"]);
        assert!(started.elapsed() < Duration::from_millis(1_400), "it did not wait for the LAN check");
    }

    #[tokio::test]
    async fn a_route_answering_after_the_head_start_still_connects_first() {
        let routes = vec![
            direct("tailnet", "https://desk.tail1.ts.net/"),
            direct("public", "https://desk.example.com/"),
        ];
        let check = checker(HashMap::from([("tailnet", (800, true)), ("public", (600, false))]));
        let connected = connect_over_routes("Desk", &routes, &check, |_, checked| {
            assert!(checked.is_some(), "an answered check hands its descriptor on");
            Box::pin(async { Ok(()) })
        })
        .await
        .unwrap();
        assert_eq!(connected.route_id, "tailnet");
    }

    #[tokio::test]
    async fn refusals_are_reported_and_the_last_failure_explains() {
        let routes = vec![direct("a", "http://192.168.1.10:3773/"), direct("b", "https://desk.example.com/")];
        let check = checker(HashMap::from([("a", (10, true)), ("b", (10, true))]));
        let error = connect_over_routes("Desk", &routes, &check, |route, _| {
            let failure = if route.id() == "a" {
                Failure::from_status(401, &serde_json::Value::Null)
            } else {
                Failure::transient(Reason::Network, "down").at(Hop::Server)
            };
            Box::pin(async move { Err::<(), _>(failure) })
        })
        .await
        .err()
        .unwrap();
        assert_eq!(error.0.reason, Reason::Network, "a transient failure keeps retrying");
        assert_eq!(error.1, vec!["a".to_owned()], "the host that refused is named");
        let one = vec![direct("a", "http://192.168.1.10:3773/")];
        let ok = connect_over_routes("Desk", &one, &check, |_, checked| {
            assert!(checked.is_none(), "a single route is not checked first");
            Box::pin(async { Ok(1) })
        })
        .await
        .unwrap();
        assert_eq!((ok.value, ok.refused.len()), (1, 0));
    }

    #[tokio::test]
    async fn nothing_answering_says_so() {
        let routes = vec![direct("a", "http://192.168.1.10:3773/"), direct("b", "http://192.168.1.11:3773/")];
        let check = checker(HashMap::from([("a", (10, false)), ("b", (10, false))]));
        let error = connect_over_routes("Desk", &routes, &check, |_, _| {
            Box::pin(async { Err::<(), _>(Failure::blocked(Reason::Authentication, "no").at(Hop::Server)) })
        })
        .await
        .err()
        .unwrap();
        assert!(error.0.blocked);
        let unsupported = connect_over_routes("Desk", &routes, &check, |_, _| {
            Box::pin(async { Err::<(), _>(Failure::blocked(Reason::Unsupported, "old")) })
        })
        .await
        .err()
        .unwrap();
        assert_eq!(unsupported.0.reason, Reason::Unsupported);
    }

    #[test]
    fn better_routes_skip_the_one_in_use_and_back_off_silent_ones() {
        let routes = vec![
            direct("lan", "http://192.168.1.10:3773/"),
            direct("tailnet", "https://desk.tail1.ts.net/"),
            SavedRoute::Relay,
        ];
        let now = Instant::now();
        let mut schedule = RouteSchedule::default();
        let ids = |routes: Vec<SavedRoute>| routes.iter().map(|r| r.id().to_owned()).collect::<Vec<_>>();
        assert_eq!(ids(better_routes(&routes, "relay", &schedule, now)), vec!["lan", "tailnet"]);
        assert!(better_routes(&routes, "lan", &schedule, now).is_empty());
        schedule.record("lan", Preflight::Silent, now);
        assert_eq!(ids(better_routes(&routes, "relay", &schedule, now)), vec!["tailnet"]);
        assert!(schedule.due("lan", now + Duration::from_secs(121)));
        schedule.record("lan", Preflight::Silent, now);
        assert!(!schedule.due("lan", now + Duration::from_secs(121)));
        schedule.cool_down("tailnet", now);
        assert!(better_routes(&routes, "relay", &schedule, now).is_empty());
        schedule.forget_silent();
        assert_eq!(ids(better_routes(&routes, "relay", &schedule, now)), vec!["lan"]);
        assert_eq!(ids(preferring(&routes, Some("relay"))), vec!["relay", "lan", "tailnet"]);
    }

    #[tokio::test]
    async fn preflight_prepares_only_an_answering_route() {
        assert_eq!(preflight(&Check::Silent, async { Ok(()) }).await, Preflight::Silent);
        assert_eq!(preflight(&Check::Unchecked, async { Ok(()) }).await, Preflight::Unchecked);
        assert_eq!(preflight(&Check::Answered(serde_json::json!({})), async { Ok(()) }).await, Preflight::Ready);
        let refused = preflight(&Check::Answered(serde_json::json!({})), async {
            Err(Failure::from_status(401, &serde_json::Value::Null))
        })
        .await;
        assert_eq!(refused, Preflight::Refused);
    }
}
