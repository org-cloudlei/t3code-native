//! `state/pullRequests.test.ts`'s routing scenarios against environments that answer in memory.

use super::*;

/// A call the fake transport saw: its environment, method and input.
type Call = (String, String, Value);

type Handler = dyn Fn(&str, &str, &Value) -> BoxFuture<'static, Result<Value, String>> + Send + Sync;

struct Fake {
    calls: Arc<Mutex<Vec<(String, String, Value)>>>,
    handler: Arc<Handler>,
}

/// Like the client's channels, a request is sent when its future first runs.
impl Transport for Fake {
    fn request(&self, env: &EnvId, tag: &'static str, payload: Value) -> BoxFuture<'static, Result<Value, String>> {
        let (calls, handler, env) = (self.calls.clone(), self.handler.clone(), env.to_string());
        async move {
            calls.lock().unwrap().push((env.clone(), tag.to_owned(), payload.clone()));
            handler(&env, tag, &payload).await
        }
        .boxed()
    }
}

fn identity(account: &str) -> Value {
    json!({"host": "github.com", "provider": "github", "viewer": "maria", "accountId": account,
        "projectTitle": "Web", "workspaceRoot": "/srv/web"})
}

fn ok(value: Value) -> BoxFuture<'static, Result<Value, String>> {
    async move { Ok(value) }.boxed()
}

fn fail(error: &str) -> BoxFuture<'static, Result<Value, String>> {
    let error = error.to_owned();
    async move { Err(error) }.boxed()
}

fn router(origin_local: bool, alternate: Option<Permission>) -> Arc<Router> {
    let router = Arc::new(Router::default());
    let mut trust = vec![(
        EnvId::new("origin"),
        Trust {
            permission: Permission::ReadWrite,
            local: origin_local,
        },
    )];
    if let Some(permission) = alternate {
        trust.push((EnvId::new("local"), Trust { permission, local: true }));
    }
    router.set_trust(trust);
    let snapshot = json!({"type": "snapshot", "config": {"environment": {"capabilities": {"pullRequestChecks": true}}}});
    router.session_up(&EnvId::new("origin"), &snapshot);
    router.session_up(&EnvId::new("local"), &snapshot);
    router
}

fn input() -> Value {
    json!({"projectId": "project-1", "host": "github.com", "repository": "acme/web", "number": 7, "action": "merge"})
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// Runs `tag` from `origin` against `handler`, and returns the result with the calls made,
/// written `env:tag`.
fn run(
    router: &Arc<Router>,
    tag: &'static str,
    input: Value,
    handler: impl Fn(&str, &str, &Value) -> BoxFuture<'static, Result<Value, String>> + Send + Sync + 'static,
) -> (Result<Value, String>, Vec<Call>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let transport: Arc<dyn Transport> = Arc::new(Fake {
        calls: calls.clone(),
        handler: Arc::new(handler),
    });
    let result = runtime().block_on(router.clone().route(transport, EnvId::new("origin"), tag, input));
    let calls = calls.lock().unwrap().clone();
    (result, calls)
}

fn named(calls: &[(String, String, Value)], tag: &str) -> Vec<String> {
    calls
        .iter()
        .filter(|(_, t, _)| t == tag)
        .map(|(env, _, _)| env.clone())
        .collect()
}

/// The scenarios' environments: the origin answers `routing`, the local alternate
/// `routingIdentity`, both act.
fn answers(local_account: &'static str) -> impl Fn(&str, &str, &Value) -> BoxFuture<'static, Result<Value, String>> + Send + Sync {
    move |env, tag, _| match (env, tag) {
        ("origin", "pullRequests.routing") => ok(identity("123")),
        ("local", "pullRequests.routingIdentity") => ok(identity(local_account)),
        _ => ok(Value::Null),
    }
}

#[test]
fn prefers_the_local_environment_with_the_same_account() {
    let router = router(false, Some(Permission::ReadWrite));
    let (result, calls) = run(&router, "pullRequests.runAction", input(), answers("123"));
    assert!(result.is_ok());
    assert_eq!(named(&calls, "pullRequests.runAction"), ["local"]);
    let sent = &calls.iter().find(|(_, t, _)| t == "pullRequests.runAction").unwrap().2;
    assert_eq!(sent["expectedAccountId"], "123");
    assert_eq!(sent["host"], "github.com");
    assert!(named(&calls, "pullRequests.invalidate").contains(&"origin".to_owned()));
    let probe = calls.iter().find(|(_, t, _)| t == "pullRequests.routingIdentity").unwrap();
    assert_eq!(probe.2, json!({"host": "github.com"}));
}

#[test]
fn falls_back_before_mutation_when_the_local_account_differs() {
    let router = router(false, Some(Permission::ReadWrite));
    let (result, calls) = run(&router, "pullRequests.runAction", input(), answers("456"));
    assert!(result.is_ok());
    assert_eq!(named(&calls, "pullRequests.runAction"), ["origin"]);
}

#[test]
fn never_retries_an_ambiguous_mutation_failure() {
    let router = router(false, Some(Permission::ReadWrite));
    let (result, calls) = run(&router, "pullRequests.runAction", input(), |env, tag, payload| {
        match (env, tag) {
            ("local", "pullRequests.runAction") => fail(r#"rpc failure: {"_tag":"PullRequestOperationError","operation":"runAction"}"#),
            _ => answers("123")(env, tag, payload),
        }
    });
    assert!(result.unwrap_err().contains("runAction"));
    assert_eq!(named(&calls, "pullRequests.runAction"), ["local"]);
}

#[test]
fn returns_a_fast_local_source_read_without_checking_identities() {
    let router = router(true, Some(Permission::ReadWrite));
    let (result, calls) = run(&router, "pullRequests.summary", input(), |_, _, payload| {
        assert_eq!(payload["allowStale"], false);
        ok(Value::Null)
    });
    assert_eq!(result, Ok(Value::Null));
    assert_eq!(calls.iter().map(|(e, t, _)| format!("{e}:{t}")).collect::<Vec<_>>(), ["origin:pullRequests.summary"]);
}

#[test]
fn keeps_single_environment_requests_free_of_identity_lookups() {
    let router = router(false, None);
    let (_, calls) = run(&router, "pullRequests.runAction", input(), answers("123"));
    assert_eq!(calls.iter().map(|(e, t, _)| format!("{e}:{t}")).collect::<Vec<_>>(), ["origin:pullRequests.runAction"]);
}

#[test]
fn keeps_a_local_origin_ahead_of_another_local_environment() {
    let router = router(true, Some(Permission::ReadWrite));
    let (_, calls) = run(&router, "pullRequests.runAction", input(), answers("123"));
    assert_eq!(named(&calls, "pullRequests.runAction"), ["origin"]);
}

#[test]
fn old_servers_keep_mutations_on_the_origin() {
    for old in ["origin", "local"] {
        let router = router(false, Some(Permission::ReadWrite));
        let (result, calls) = run(&router, "pullRequests.runAction", input(), move |env, tag, payload| {
            match (env, tag) {
                (env, "pullRequests.routing" | "pullRequests.routingIdentity") if env == old => {
                    fail("rpc failure: Unknown request tag")
                }
                _ => answers("123")(env, tag, payload),
            }
        });
        assert!(result.is_ok());
        assert_eq!(named(&calls, "pullRequests.runAction"), ["origin"], "{old} is old");
    }
}

#[test]
fn returns_a_successful_mutation_when_source_invalidation_stalls() {
    let router = router(false, Some(Permission::ReadWrite));
    let started = std::time::Instant::now();
    let (result, calls) = run(&router, "pullRequests.runAction", input(), |env, tag, payload| {
        match (env, tag) {
            ("origin", "pullRequests.invalidate") => std::future::pending().boxed(),
            _ => answers("123")(env, tag, payload),
        }
    });
    assert!(result.is_ok());
    assert_eq!(named(&calls, "pullRequests.runAction"), ["local"]);
    assert!(started.elapsed() < Duration::from_secs(5), "the stalled reader times out");
}

#[test]
fn does_not_dispatch_after_trust_or_the_alternate_goes_during_the_probe() {
    for change in ["revoked", "disabled"] {
        let router = router(false, Some(Permission::ReadWrite));
        let during = router.clone();
        let (result, calls) = run(&router, "pullRequests.runAction", input(), move |env, tag, payload| {
            if (env, tag) == ("local", "pullRequests.routingIdentity") {
                let local = Trust { permission: Permission::Off, local: true };
                let origin = Trust { permission: Permission::ReadWrite, local: false };
                during.set_trust(match change {
                    "revoked" => vec![(EnvId::new("origin"), origin), (EnvId::new("local"), local)],
                    _ => vec![(EnvId::new("origin"), origin)],
                });
            }
            answers("123")(env, tag, payload)
        });
        assert!(result.is_ok());
        assert_eq!(named(&calls, "pullRequests.runAction"), ["origin"], "{change}");
    }
}

#[test]
fn keeps_mutations_on_the_origin_when_the_alternate_is_off_or_read_only() {
    for permission in [Permission::Off, Permission::Read] {
        let router = router(false, Some(permission));
        let (_, calls) = run(&router, "pullRequests.runAction", input(), answers("123"));
        assert_eq!(named(&calls, "pullRequests.runAction"), ["origin"]);
        assert!(named(&calls, "pullRequests.routingIdentity").is_empty());
    }
}

#[test]
fn preserves_a_local_source_account_rejection_when_alternate_accounts_differ() {
    let router = router(true, Some(Permission::ReadWrite));
    let rejection = r#"rpc failure: {"_tag":"PullRequestOperationError","operation":"routeIdentity"}"#;
    let (result, calls) = run(&router, "pullRequests.runAction", input(), move |env, tag, payload| {
        match (env, tag) {
            ("origin", "pullRequests.runAction") => fail(rejection),
            _ => answers("456")(env, tag, payload),
        }
    });
    assert_eq!(result, Err(rejection.to_owned()));
    assert_eq!(named(&calls, "pullRequests.runAction"), ["origin"]);
    assert_eq!(calls.iter().find(|(_, t, _)| t == "pullRequests.runAction").unwrap().2["expectedAccountId"], "123");
}

#[test]
fn a_remote_origin_reads_through_a_trusted_local_machine() {
    let router = router(false, Some(Permission::Read));
    let reference = json!({"projectId": "project-1", "repository": "acme/web", "number": 7});
    let (result, calls) = run(&router, "pullRequests.detail", reference, |env, tag, payload| match (env, tag) {
        ("local", "pullRequests.detail") => {
            assert_eq!(payload["expectedAccountId"], "123");
            assert_eq!(payload["allowStale"], false);
            ok(json!({"projectId": "elsewhere", "state": "merged", "isDraft": false}))
        }
        ("origin", "pullRequests.detail") => fail("origin never reads"),
        _ => answers("123")(env, tag, payload),
    });
    let result = result.unwrap();
    assert_eq!(result["projectId"], "project-1", "the origin's project");
    assert_eq!(result["projectTitle"], "Web");
    assert_eq!(result["workspaceRoot"], "/srv/web");
    assert_eq!(named(&calls, "pullRequests.detail"), ["local"]);
    // The origin hears the state the read saw (sent on its own task).
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while router.used.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {}
    assert_eq!(router.used.lock().unwrap()[0].1.targets, [EnvId::new("local")]);
}

#[test]
fn a_failed_routed_read_falls_back_to_the_origin_then_to_stale_data() {
    let router = router(false, Some(Permission::Read));
    let reference = json!({"projectId": "project-1", "repository": "acme/web", "number": 7});
    let (result, calls) = run(&router, "pullRequests.summary", reference, |env, tag, payload| match (env, tag) {
        (_, "pullRequests.summary") if payload.get("allowStale") == Some(&json!(false)) => fail("host down"),
        ("origin", "pullRequests.summary") => ok(json!({"stale": true})),
        _ => answers("123")(env, tag, payload),
    });
    assert_eq!(result.unwrap()["stale"], true);
    assert_eq!(named(&calls, "pullRequests.summary"), ["local", "origin", "origin"]);
}

#[test]
fn checks_skip_a_machine_that_cannot_read_them() {
    let router = router(false, Some(Permission::Read));
    router.session_up(&EnvId::new("local"), &json!({"type": "snapshot", "config": {"environment": {"capabilities": {}}}}));
    let reference = json!({"projectId": "project-1", "repository": "acme/web", "number": 7});
    let (_, calls) = run(&router, "pullRequests.checks", reference, answers("123"));
    assert_eq!(named(&calls, "pullRequests.checks"), ["origin"]);
    assert!(named(&calls, "pullRequests.routing").is_empty());
}

#[test]
fn concurrent_reads_share_one_probe_and_recheck_trust_after_it() {
    let router = router(false, Some(Permission::Read));
    let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (counted, released, revoke) = (probes.clone(), release.clone(), router.clone());
    let transport: Arc<dyn Transport> = Arc::new(Fake {
        calls: calls.clone(),
        handler: Arc::new(move |env, tag, payload| match (env, tag) {
            ("local", "pullRequests.routingIdentity") => {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (released, revoke) = (released.clone(), revoke.clone());
                async move {
                    released.notified().await;
                    revoke.set_trust(vec![(EnvId::new("origin"), Trust { permission: Permission::ReadWrite, local: false })]);
                    Ok(identity("123"))
                }
                .boxed()
            }
            _ => answers("123")(env, tag, payload),
        }),
    });
    let reference = json!({"projectId": "project-1", "repository": "acme/web", "number": 7});
    let rt = runtime();
    let reads = rt.block_on(async {
        let a = tokio::spawn(router.clone().route(transport.clone(), EnvId::new("origin"), "pullRequests.summary", reference.clone()));
        let b = tokio::spawn(router.clone().route(transport.clone(), EnvId::new("origin"), "pullRequests.summary", reference.clone()));
        while probes.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.notify_waiters();
        (a.await.unwrap(), b.await.unwrap())
    });
    assert_eq!(reads, (Ok(Value::Null), Ok(Value::Null)));
    assert_eq!(probes.load(std::sync::atomic::Ordering::SeqCst), 1, "one shared probe");
    let calls = calls.lock().unwrap().clone();
    assert_eq!(named(&calls, "pullRequests.summary"), ["origin", "origin"], "revoked meanwhile");
}

#[test]
fn a_refresh_reaches_the_machines_that_answered_routed_reads() {
    let router = router(false, Some(Permission::Read));
    let reference = json!({"projectId": "project-1", "repository": "acme/web", "number": 7});
    let (_, _) = run(&router, "pullRequests.detail", reference.clone(), answers("123"));
    let (_, calls) = run(&router, "pullRequests.invalidate", json!({"reference": reference}), answers("123"));
    let mut targets = named(&calls, "pullRequests.invalidate");
    targets.sort();
    assert_eq!(targets, ["local", "origin", "origin"]);
    let forwarded = calls
        .iter()
        .find(|(env, t, _)| env == "local" && t == "pullRequests.invalidate")
        .unwrap();
    assert_eq!(forwarded.2["reference"]["host"], "github.com", "the verified host");
}

#[test]
fn routed_inputs_are_pull_request_references() {
    assert!(is_ref(&json!({"projectId": "p", "repository": "a/b", "number": 1})));
    assert!(!is_ref(&json!({"projectId": "p", "repository": "a/b", "number": 0})));
    assert!(!is_ref(&json!({"projectId": "p", "repository": " ", "number": 1})));
    assert!(!is_ref(&json!({"projectId": "p", "repository": "a/b", "number": 1, "allowStale": "yes"})));
    assert!(is_invalidation(&json!({})));
    assert!(!is_invalidation(&json!({"reference": {"projectId": "p"}})));
    assert!(matches_reference(
        &json!({"projectId": "p", "repository": "Acme/Web", "number": 7, "host": "GitHub.com"}),
        &json!({"projectId": "p", "repository": "acme/web", "number": 7, "host": "github.com"}),
    ));
    assert!(rejected_before_dispatch("Not connected"));
    assert!(!rejected_before_dispatch("rpc failure: connection lost after dispatch"));
}
