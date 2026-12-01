//! A saved remote environment's supervisor (`connection/supervisor.ts`): it connects over the
//! best route that answers, backs off between attempts, waits for a retry when blocked, moves to
//! a better route when one answers while connected, and renews key-bound tokens in place.

use super::*;
use crate::environment::Via;
use crate::environment::connect::store::Endpoint as Address;
use crate::environment::dial::{self, Check, Preflight, RouteSchedule};
use crate::environment::routes::{credential_connection_id, route_keeps_its_host, usable_routes};
use std::sync::Mutex;
use tokio::sync::Notify;

#[derive(Clone)]
pub(super) struct Context {
    pub env: EnvId,
    pub label: String,
    pub http: reqwest::Client,
    pub connect: Arc<Connect>,
    pub events: Emitter,
}

/// How a key-bound token is renewed before it expires.
#[derive(Clone)]
enum Renewal {
    /// Through T3 Connect, which mints a new session for the same key.
    Relay,
    /// With the host itself, from the credential saved on `route`.
    Direct { route: String, http_base: String },
}

struct Prepared {
    endpoint: Endpoint,
    renewal: Option<(Renewal, i64)>,
}

/// `credentialMissingError`.
fn credential_missing(connection_id: &str) -> Failure {
    Failure::blocked(
        Reason::Authentication,
        crate::i18n::t_with("Connection credential {connectionId} is unavailable.", &[("connectionId", connection_id)]),
    )
    .at(Hop::Device)
}

fn missing_key() -> Failure {
    Failure::blocked(Reason::Configuration, crate::i18n::t("Could not load the environment authorization key."))
}

/// `checkRoute`: whether a direct address answers as this environment. The descriptor is
/// public, so this sends no credential to whatever answers at a saved LAN address elsewhere.
fn check_fn(ctx: &Context) -> dial::CheckFn {
    let http = ctx.http.clone();
    let env = ctx.env.as_str().to_owned();
    Box::new(move |route: SavedRoute| {
        let http = http.clone();
        let env = env.clone();
        Box::pin(async move {
            let Some(base) = route.http_base_url().map(str::to_owned) else {
                return Check::Unchecked;
            };
            match auth::descriptor(&http, &base, dial::ROUTE_CHECK_TIMEOUT).await {
                Ok(descriptor)
                    if descriptor.get("environmentId").and_then(Value::as_str) == Some(env.as_str()) =>
                {
                    Check::Answered(descriptor)
                }
                _ => Check::Silent,
            }
        })
    })
}

/// `verifyDirectEndpoint`: a saved address can belong to another machine on another network,
/// so it must answer as this environment before a credential goes there.
async fn verify(ctx: &Context, route: &SavedRoute, base: &str, checked: Option<Value>) -> Result<Value, Failure> {
    let descriptor = match checked.filter(|_| route_keeps_its_host(route)) {
        Some(descriptor) => descriptor,
        None => {
            let timeout = if crate::environment::routes::is_nearby_address(base) {
                Duration::from_secs(3)
            } else {
                auth::REMOTE_REQUEST_TIMEOUT
            };
            auth::descriptor(&ctx.http, base, timeout)
                .await
                .map_err(|failure| failure.via(Via::Direct))?
        }
    };
    let actual = descriptor
        .get("environmentId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if actual != ctx.env.as_str() {
        return Err(authorize::environment_mismatch(ctx.env.as_str(), &actual));
    }
    let _ = ctx.events.send(Event::Descriptor(descriptor.clone())).await;
    if let Some(failure) = crate::environment::compatibility_failure(&descriptor) {
        return Err(failure);
    }
    Ok(descriptor)
}

fn dpop_endpoint(key: Arc<dpop::Key>, address: &Address, token: String, socket_url: String, method: &'static str) -> Endpoint {
    Endpoint {
        http_base: address.http_base_url.clone(),
        ws_base: address.ws_base_url.clone(),
        auth: Auth::Dpop {
            key,
            token: Arc::new(RwLock::new(token)),
        },
        method,
        socket_url: Some(socket_url),
    }
}

async fn renew_credential(
    ctx: &Context,
    key: &dpop::Key,
    credential_route: &str,
    address: &Address,
    credential: &DpopCredential,
) -> Result<DpopCredential, Failure> {
    let (access_token, expires_at_epoch_ms) =
        authorize::renew_direct(&ctx.http, key, &address.http_base_url, &credential.access_token).await?;
    let renewed = DpopCredential {
        access_token,
        expires_at_epoch_ms,
    };
    let _ = ctx
        .events
        .send(Event::RouteCredential {
            route: credential_route.to_owned(),
            credential: renewed.clone(),
        })
        .await;
    Ok(renewed)
}

/// `authorizeDirectDpop`: a saved address paired with this device's key, renewed with the host
/// before use when it is about to expire, and once more if the host refuses it early.
async fn direct_dpop(
    ctx: &Context,
    credential_route: &str,
    address: &Address,
    mut credential: DpopCredential,
) -> Result<Prepared, Failure> {
    let key = ctx.connect.key().ok_or_else(missing_key)?;
    if credential.expires_at_epoch_ms - authorize::REFRESH_SKEW_MS <= auth::now_ms() as i64 {
        credential = renew_credential(ctx, &key, credential_route, address, &credential).await?;
    }
    let mut opened = authorize::socket_url(
        &ctx.http,
        &key,
        &address.http_base_url,
        &address.ws_base_url,
        &credential.access_token,
        Via::Direct,
        None,
    )
    .await;
    // A token the host refuses before its expiry, such as after a clock jump, renews once.
    if opened.as_ref().err().is_some_and(|failure| failure.http_status == Some(401)) {
        credential = renew_credential(ctx, &key, credential_route, address, &credential).await?;
        opened = authorize::socket_url(
            &ctx.http,
            &key,
            &address.http_base_url,
            &address.ws_base_url,
            &credential.access_token,
            Via::Direct,
            None,
        )
        .await;
    }
    let socket_url = opened?;
    Ok(Prepared {
        endpoint: dpop_endpoint(key.clone(), address, credential.access_token, socket_url, "direct"),
        renewal: Some((
            Renewal::Direct {
                route: credential_route.to_owned(),
                http_base: address.http_base_url.clone(),
            },
            credential.expires_at_epoch_ms,
        )),
    })
}

/// The connection broker for one route (`connection/resolver.ts`): its credential checked and a
/// socket URL authorized.
async fn prepare(ctx: &Context, routes: &[SavedRoute], route: &SavedRoute, checked: Option<Value>) -> Result<Prepared, Failure> {
    match route {
        SavedRoute::Relay => {
            let key = ctx.connect.key().ok_or_else(missing_key)?;
            let authorized = authorize::authorize(&ctx.connect, &ctx.http, ctx.env.as_str(), None).await?;
            let _ = ctx.events.send(Event::Descriptor(authorized.descriptor.clone())).await;
            if let Some(failure) = crate::environment::compatibility_failure(&authorized.descriptor) {
                return Err(failure);
            }
            let address = Address {
                http_base_url: authorized.http_base_url,
                ws_base_url: authorized.ws_base_url,
            };
            Ok(Prepared {
                endpoint: dpop_endpoint(key, &address, authorized.access_token, authorized.socket_url, "relay"),
                renewal: Some((Renewal::Relay, authorized.expires_at_epoch_ms)),
            })
        }
        SavedRoute::Bearer {
            t3_connect: true,
            http_base_url,
            ws_base_url,
            ..
        } => {
            let key = ctx.connect.key().ok_or_else(missing_key)?;
            let address = Address {
                http_base_url: http_base_url.clone(),
                ws_base_url: ws_base_url.clone(),
            };
            let authorized =
                authorize::authorize(&ctx.connect, &ctx.http, ctx.env.as_str(), Some(&address)).await?;
            let _ = ctx.events.send(Event::Descriptor(authorized.descriptor.clone())).await;
            if let Some(failure) = crate::environment::compatibility_failure(&authorized.descriptor) {
                return Err(failure);
            }
            Ok(Prepared {
                endpoint: dpop_endpoint(key, &address, authorized.access_token, authorized.socket_url, "direct"),
                renewal: Some((Renewal::Relay, authorized.expires_at_epoch_ms)),
            })
        }
        SavedRoute::Bearer {
            connection_id,
            http_base_url,
            ws_base_url,
            ..
        } => {
            // A learned route borrows the credential of the route it was learned over.
            let credential_id = credential_connection_id(connection_id);
            let owner = if credential_id == connection_id {
                Some(route)
            } else {
                routes.iter().find(|r| r.id() == credential_id)
            };
            let Some(SavedRoute::Bearer { token, dpop, .. }) = owner else {
                return Err(credential_missing(connection_id));
            };
            verify(ctx, route, http_base_url, checked).await?;
            let address = Address {
                http_base_url: http_base_url.clone(),
                ws_base_url: ws_base_url.clone(),
            };
            if let Some(credential) = dpop {
                return direct_dpop(ctx, credential_id, &address, credential.clone()).await;
            }
            if token.is_empty() {
                return Err(credential_missing(connection_id));
            }
            let ticket = auth::websocket_ticket(&ctx.http, http_base_url, token)
                .await
                .map_err(|failure| failure.via(Via::Direct))?;
            Ok(Prepared {
                endpoint: Endpoint {
                    http_base: http_base_url.clone(),
                    ws_base: ws_base_url.clone(),
                    auth: Auth::Bearer(token.clone()),
                    method: "direct",
                    socket_url: Some(auth::socket_url_via(ws_base_url, &ticket, "direct")),
                },
                renewal: None,
            })
        }
        SavedRoute::Ssh {
            connection_id,
            target,
            token,
        } => {
            let prepared = crate::environment::ssh::prepare(
                &ctx.http,
                ctx.env.as_str(),
                connection_id,
                target,
                (!token.is_empty()).then_some(token.as_str()),
            )
            .await?;
            if prepared.token != *token {
                let _ = ctx
                    .events
                    .send(Event::SshCredential {
                        route: connection_id.clone(),
                        token: prepared.token.clone(),
                    })
                    .await;
            }
            verify(ctx, route, &prepared.http_base_url, None).await?;
            let ticket = auth::websocket_ticket(&ctx.http, &prepared.http_base_url, &prepared.token).await?;
            Ok(Prepared {
                endpoint: Endpoint {
                    http_base: prepared.http_base_url.clone(),
                    ws_base: prepared.ws_base_url.clone(),
                    auth: Auth::Bearer(prepared.token),
                    method: "ssh",
                    socket_url: Some(auth::socket_url_via(&prepared.ws_base_url, &ticket, "ssh")),
                },
                renewal: None,
            })
        }
    }
}

/// `renewDpopBeforeExpiry`: renews a live socket's token a minute before it expires, so the
/// server moves the socket to the new session instead of closing it.
async fn renew(ctx: Context, token: Arc<RwLock<String>>, renewal: Renewal, mut expires_at: i64) {
    let Some(key) = ctx.connect.key() else { return };
    loop {
        let now = auth::now_ms() as i64;
        // Past expiry the server has closed a T3 Connect socket. A direct socket stays open for
        // its session's whole renewal window, so it keeps retrying until a blocked credential.
        if matches!(renewal, Renewal::Relay) && now >= expires_at {
            return;
        }
        // The floor spaces out retries and keeps a wall-clock jump from spinning.
        let floor = if now < expires_at { 5_000 } else { authorize::REFRESH_SKEW_MS };
        let wait = floor.max(expires_at - authorize::REFRESH_SKEW_MS - now);
        tokio::time::sleep(Duration::from_millis(wait as u64)).await;
        let renewed = match &renewal {
            Renewal::Relay => authorize::environment_token(&ctx.connect, &ctx.http, ctx.env.as_str(), None)
                .await
                .map(|(token, _)| (token.access_token, token.expires_at_epoch_ms)),
            Renewal::Direct { route, http_base } => {
                let current = token.read().unwrap_or_else(|e| e.into_inner()).clone();
                let renewed = authorize::renew_direct(&ctx.http, &key, http_base, &current).await;
                if let Ok((access_token, expires_at_epoch_ms)) = &renewed {
                    let _ = ctx
                        .events
                        .send(Event::RouteCredential {
                            route: route.clone(),
                            credential: DpopCredential {
                                access_token: access_token.clone(),
                                expires_at_epoch_ms: *expires_at_epoch_ms,
                            },
                        })
                        .await;
                }
                renewed
            }
        };
        match renewed {
            Ok((access_token, expires)) => {
                *token.write().unwrap_or_else(|e| e.into_inner()) = access_token;
                expires_at = expires_at.max(expires);
            }
            // A relay blip retries until expiry; a blocked credential ends the loop.
            Err(failure) if failure.blocked => return,
            Err(_) => {}
        }
    }
}

/// `checkBetterRoutes`, every minute while a route ahead of the one in use exists, and at once
/// when the routes change: the first one that answers and authorizes ends the session.
async fn better_routes(
    ctx: Context,
    routes: Arc<Mutex<Vec<SavedRoute>>>,
    nudge: Arc<Notify>,
    active: String,
    schedule: Arc<Mutex<RouteSchedule>>,
    switch: async_channel::Sender<String>,
    mut refused: Vec<String>,
) {
    let check = check_fn(&ctx);
    loop {
        let current = routes.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let ahead = usable_routes(&current).iter().position(|r| r.id() == active).unwrap_or(0) > 0;
        if ahead {
            tokio::select! {
                _ = tokio::time::sleep(dial::BETTER_ROUTE_CHECK_INTERVAL) => {}
                _ = nudge.notified() => {}
            }
        } else {
            nudge.notified().await;
            continue;
        }
        let current = routes.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let now = tokio::time::Instant::now();
        let better = dial::better_routes(&current, &active, &schedule.lock().unwrap_or_else(|e| e.into_inner()), now);
        if better.is_empty() {
            continue;
        }
        let results = futures_util::future::join_all(better.iter().map(|route| {
            let (ctx, check, current) = (&ctx, &check, &current);
            async move {
                let checked = check(route.clone()).await;
                let descriptor = match &checked {
                    Check::Answered(descriptor) => Some(descriptor.clone()),
                    _ => None,
                };
                let prepared = async move { prepare(ctx, current, route, descriptor).await.map(|_| ()) };
                dial::preflight(&checked, prepared).await
            }
        }))
        .await;
        {
            let mut schedule = schedule.lock().unwrap_or_else(|e| e.into_inner());
            for (route, result) in better.iter().zip(&results) {
                schedule.record(route.id(), *result, now);
            }
        }
        let newly: Vec<String> = better
            .iter()
            .zip(&results)
            .filter(|(route, result)| **result == Preflight::Refused && !refused.iter().any(|id| id == route.id()))
            .map(|(route, _)| route.id().to_owned())
            .collect();
        if !newly.is_empty() {
            refused.extend(newly);
            let _ = ctx
                .events
                .send(Event::State(SupervisorState {
                    phase: SupervisorPhase::Connected,
                    active_route: Some(active.clone()),
                    refused_routes: refused.clone(),
                    ..Default::default()
                }))
                .await;
        }
        if let Some(index) = results.iter().position(|r| *r == Preflight::Ready) {
            let _ = switch.send(better[index].id().to_owned()).await;
            return;
        }
    }
}

/// Dials the routes in order, backs off between attempts as the supervisor does, and waits for
/// a retry when blocked.
pub(super) async fn supervise(ctx: Context, routes: Vec<SavedRoute>, commands: async_channel::Receiver<Command>) {
    let mut durable = Durable {
        routes: Some(routes),
        ..Default::default()
    };
    let mut attempt = 0u32;
    let mut backoff_failures = 0u32;
    let mut approval_waits = 0u32;
    // Outlives sessions so a reconnect shows a refusal seen earlier; a route leaves once it connects.
    let mut refused: Vec<String> = Vec::new();
    let mut last_failure: Option<Failure> = None;
    let mut preferred: Option<String> = None;
    let schedule = Arc::new(Mutex::new(RouteSchedule::default()));
    let events = ctx.events.clone();
    loop {
        attempt += 1;
        let state = move |phase, last_failure: Option<Failure>, retry_at, refused: &Vec<String>| SupervisorState {
            phase,
            attempt,
            last_failure,
            retry_at,
            active_route: None,
            refused_routes: refused.clone(),
        };
        let _ = events
            .send(Event::State(state(SupervisorPhase::Connecting, last_failure.clone(), None, &refused)))
            .await;
        let saved = durable.routes.clone().unwrap_or_default();
        let switching = preferred.take();
        let ordered = dial::preferring(&saved, switching.as_deref());
        let check = check_fn(&ctx);
        let connected = dial::connect_over_routes(&ctx.label, &ordered, &check, |route, checked| {
            let (ctx, saved) = (&ctx, &saved);
            Box::pin(async move {
                let prepared = prepare(ctx, saved, &route, checked).await?;
                let opened = open(&prepared.endpoint, &ctx.http).await?;
                Ok((prepared, opened))
            })
        })
        .await;
        let started = tokio::time::Instant::now();
        let (established, failure) = match connected {
            Ok(connected) => {
                if let Some(target) = &switching
                    && *target != connected.route_id
                {
                    schedule
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .cool_down(target, tokio::time::Instant::now());
                }
                refused.retain(|id| *id != connected.route_id);
                for id in connected.refused {
                    if !refused.contains(&id) {
                        refused.push(id);
                    }
                }
                let route_id = connected.route_id;
                let (prepared, opened) = connected.value;
                let shared = Arc::new(Mutex::new(saved.clone()));
                let nudge = Arc::new(Notify::new());
                let (switch_tx, switch_rx) = async_channel::bounded(1);
                let checks = tokio::spawn(better_routes(
                    ctx.clone(),
                    shared.clone(),
                    nudge.clone(),
                    route_id.clone(),
                    schedule.clone(),
                    switch_tx,
                    refused.clone(),
                ));
                let renewal = match (&prepared.endpoint.auth, prepared.renewal.clone()) {
                    (Auth::Dpop { token, .. }, Some((renewal, expires))) => {
                        Some(tokio::spawn(renew(ctx.clone(), token.clone(), renewal, expires)))
                    }
                    _ => None,
                };
                let learns = saved
                    .iter()
                    .find(|r| r.id() == route_id)
                    .is_some_and(|r| !matches!(r, SavedRoute::Ssh { .. }));
                let hooks = Hooks {
                    switch: Some(switch_rx),
                    routes: Some((shared, nudge)),
                    learn: learns,
                    refused: refused.clone(),
                };
                let result = session(
                    &ctx.http,
                    &prepared.endpoint,
                    None,
                    &commands,
                    &events,
                    &mut durable,
                    &route_id,
                    Some(opened),
                    hooks,
                )
                .await;
                checks.abort();
                if let Some(renewal) = renewal {
                    renewal.abort();
                }
                match result {
                    Ok((SessionEnd::Shutdown(done), _)) => {
                        let _ = done.send(());
                        return;
                    }
                    Ok((SessionEnd::Dropped, _)) => return,
                    Ok((SessionEnd::BetterRoute(route), _)) => {
                        preferred = Some(route);
                        last_failure = None;
                        attempt = 0;
                        continue;
                    }
                    Ok((_, up)) => (
                        up,
                        Failure::transient(Reason::Transport, "The connection closed.").at(Hop::Server),
                    ),
                    Err((failure, up)) => (up, failure),
                }
            }
            Err(exhausted) => {
                let (failure, refusing) = *exhausted;
                if let Some(target) = &switching {
                    schedule
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .cool_down(target, tokio::time::Instant::now());
                }
                for id in refusing {
                    if !refused.contains(&id) {
                        refused.push(id);
                    }
                }
                (false, failure)
            }
        };
        if established && started.elapsed() >= Duration::from_millis(crate::environment::BACKOFF_RESET_AFTER_MS) {
            backoff_failures = 0;
            approval_waits = 0;
            attempt = 1;
        }
        // Losing a live session is not a failed connection; its replacement reports one.
        last_failure = if established { None } else { Some(failure.clone()) };
        if failure.blocked {
            let _ = events
                .send(Event::State(state(SupervisorPhase::Blocked, Some(failure), None, &refused)))
                .await;
            match wait(&commands, None, &mut durable).await {
                Wake::Stop => return,
                _ => {
                    backoff_failures = 0;
                    attempt = 0;
                    continue;
                }
            }
        }
        let first_loss = established && backoff_failures == 0;
        let awaiting = failure.reason == Reason::ApprovalPending;
        if awaiting {
            approval_waits += 1;
        }
        let fast_approval = awaiting && approval_waits <= crate::environment::APPROVAL_FAST_RETRIES;
        if !fast_approval {
            backoff_failures += 1;
        }
        let random: f64 = rand::random();
        let delay_ms = if fast_approval {
            crate::environment::APPROVAL_RETRY_MS
        } else if first_loss {
            (crate::environment::SESSION_LOSS_RETRY_MS as f64 * (0.5 + random / 2.)).round() as u64
        } else if awaiting {
            crate::environment::APPROVAL_RETRY_MS
                .max(crate::environment::retry_delay_ms(backoff_failures - 1, random))
        } else {
            crate::environment::retry_delay_ms(backoff_failures - 1, random)
        };
        let _ = events
            .send(Event::State(state(
                SupervisorPhase::Backoff,
                last_failure.clone(),
                Some(auth::now_ms() as i64 + delay_ms as i64),
                &refused,
            )))
            .await;
        match wait(&commands, Some(Duration::from_millis(delay_ms)), &mut durable).await {
            Wake::Stop => return,
            Wake::Retry => {
                backoff_failures = 0;
                approval_waits = 0;
                schedule.lock().unwrap_or_else(|e| e.into_inner()).forget_silent();
            }
            Wake::Elapsed | Wake::Restart => {}
        }
    }
}
