//! The client against fake environments: plain HTTP for the descriptor, pairing and tickets,
//! and a WebSocket that speaks enough Effect RPC to serve a config, a shell and unary calls.

use super::*;
use crate::environment::catalog::SavedEnvironment;
use futures_util::{SinkExt, StreamExt};
use std::sync::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

struct Fake {
    http_base: String,
    ws_base: String,
    /// RPC tags the socket received, in order.
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    /// Whether the ticket route accepts the token (false: the session was revoked).
    accept: Arc<std::sync::atomic::AtomicBool>,
    /// History page requests: the path and the orchestration protocol header.
    pages: Arc<Mutex<Vec<(String, String)>>>,
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

async fn respond(stream: &mut tokio::net::TcpStream, status: u16, body: Value) {
    let body = body.to_string();
    let reason = if status == 200 { "OK" } else { "Error" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<(String, String, String, String, String)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = head.lines();
    let mut request = lines.next()?.split(' ');
    let method = request.next()?.to_owned();
    let path = request.next()?.to_owned();
    let mut length = 0;
    let mut authorization = String::new();
    let mut protocol = String::new();
    for line in lines {
        let lower = line.to_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("authorization:") {
            authorization = line["authorization:".len()..].trim().to_owned();
        }
        if let Some(value) = lower.strip_prefix("x-t3-orchestration-protocol:") {
            protocol = value.trim().to_owned();
        }
    }
    while buffer.len() < header_end + length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&buffer[header_end..]).to_string();
    Some((method, path, authorization, body, protocol))
}

/// Starts a fake environment `id` holding `threads` in project `project`.
async fn fake(id: &'static str, label: &'static str, project: &'static str, threads: Vec<&'static str>) -> Fake {
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_base = format!("http://{}/", http.local_addr().unwrap());
    let ws_base = format!("ws://{}/", ws.local_addr().unwrap());
    let accept = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let pages: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let accepting = accept.clone();
    let paged = pages.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = http.accept().await {
            let accept = accepting.clone();
            let paged = paged.clone();
            tokio::spawn(async move {
                let Some((method, path, authorization, body, protocol)) = read_request(&mut stream).await else {
                    return;
                };
                match (method.as_str(), path.as_str()) {
                    ("GET", path) if path.starts_with("/api/orchestration/threads/") && authorization == "Bearer tok-1" => {
                        paged.lock().unwrap().push((path.to_owned(), protocol));
                        respond(&mut stream, 200, json!({
                            "snapshotSequence": 9,
                            "ids": ["t1", "old-1"],
                            "items": [{"position": 0, "visibility": "local", "sourceThreadId": 0, "sourceItemId": 1,
                                "item": {"id": 1, "threadId": 0, "type": "user_message", "ordinal": 1}}],
                            "nextCursor": null,
                            "hasMoreHistory": false,
                        }))
                        .await
                    }
                    ("GET", "/.well-known/t3/environment") => {
                        respond(&mut stream, 200, json!({
                            "environmentId": id, "label": label, "serverVersion": "9.9.9", "orchestrationProtocolVersion": 2,
                            "platform": {"os": "linux", "arch": "x64"}, "capabilities": {},
                        }))
                        .await
                    }
                    ("POST", "/oauth/token") if body.contains("subject_token=GOODCODE") => {
                        respond(&mut stream, 200, json!({"access_token": "tok-1", "token_type": "Bearer", "expires_in": 3600})).await
                    }
                    ("POST", "/oauth/token") => {
                        respond(&mut stream, 401, json!({"_tag": "EnvironmentAuthInvalidError", "code": "auth_invalid", "traceId": "trace-1"})).await
                    }
                    ("POST", "/api/auth/websocket-ticket/rpc")
                        if authorization == "Bearer tok-1"
                            && accept.load(std::sync::atomic::Ordering::Relaxed) =>
                    {
                        respond(&mut stream, 200, json!({"ticket": "tick"})).await
                    }
                    ("POST", "/api/auth/websocket-ticket/rpc") => {
                        respond(&mut stream, 401, json!({"code": "auth_invalid", "traceId": "trace-2"})).await
                    }
                    _ => respond(&mut stream, 404, json!({})).await,
                }
            });
        }
    });
    let recorded = calls.clone();
    let thread_opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    tokio::spawn(async move {
        while let Ok((stream, _)) = ws.accept().await {
            let recorded = recorded.clone();
            let threads = threads.clone();
            let thread_opens = thread_opens.clone();
            tokio::spawn(async move {
                let Ok(socket) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                let (mut sink, mut source) = socket.split();
                while let Some(Ok(Message::Text(text))) = source.next().await {
                    let Ok(message) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    if message["_tag"] != "Request" {
                        continue;
                    }
                    let tag = message["tag"].as_str().unwrap_or_default().to_owned();
                    recorded.lock().unwrap().push((tag.clone(), message["payload"].clone()));
                    let request_id = message["id"].clone();
                    let reply = match tag.as_str() {
                        "subscribeServerConfig" => json!({"_tag": "Chunk", "requestId": request_id, "values": [{
                            "type": "snapshot",
                            "config": {"environment": {"environmentId": id, "label": label, "serverVersion": "9.9.9"}, "settings": {}, "keybindings": [], "providers": []},
                        }]}),
                        "orchestration.subscribeShell" => json!({"_tag": "Chunk", "requestId": request_id, "values": [{
                            "kind": "snapshot",
                            "snapshot": {
                                "snapshotSequence": 1,
                                "projects": [{"id": project, "title": project, "workspaceRoot": format!("/srv/{project}")}],
                                "threads": threads.iter().map(|t| json!({"id": t, "projectId": project, "title": t, "status": "idle"})).collect::<Vec<_>>(),
                            },
                        }]}),
                        "orchestration.subscribeThread" => json!({"_tag": "Chunk", "requestId": request_id, "values": [
                            {"kind": "snapshot", "snapshotSequence": 7, "hasMoreHistory": true, "historyCursor": "c1",
                             "projection": {"thread": {"id": "t1"}, "visibleTurnItems": []}},
                            {"kind": "synchronized"},
                            {"kind": "event", "sequence": 8, "event": {"type": "plan.updated", "payload": {"id": "p"}}},
                        ]}),
                        "pullRequests.routing" | "pullRequests.routingIdentity" => json!({"_tag": "Exit", "requestId": request_id, "exit": {"_tag": "Success", "value": {
                            "host": "github.com", "provider": "github", "viewer": "maria", "accountId": "123",
                            "projectTitle": project, "workspaceRoot": format!("/srv/{project}"),
                        }}}),
                        _ => json!({"_tag": "Exit", "requestId": request_id, "exit": {"_tag": "Success", "value": {"from": id}}}),
                    };
                    if sink.send(Message::text(reply.to_string())).await.is_err() {
                        return;
                    }
                    // The test drops the first socket that streams a thread.
                    if tag == "orchestration.subscribeThread" {
                        thread_opens.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    if tag == "test.dropSocket" {
                        return;
                    }
                }
            });
        }
    });
    Fake {
        http_base,
        ws_base,
        calls,
        accept,
        pages,
    }
}

fn saved(fake: &Fake, id: &str, token: &str) -> SavedEnvironment {
    SavedEnvironment {
        environment_id: id.into(),
        label: id.into(),
        routes: vec![SavedRoute::bearer(
            format!("bearer:{id}:x"),
            fake.http_base.clone(),
            fake.ws_base.clone(),
            token.into(),
        )],
        enabled: true,
        descriptor: None,
    }
}

/// The next client event, or a failure once `deadline` passes with none.
fn next_event(client: &ClientHandle, deadline: std::time::Instant, waiting_for: &str) -> (EnvId, Event) {
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    let timer = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    timer
        .block_on(async { tokio::time::timeout(left, client.events.recv()).await })
        .unwrap_or_else(|_| panic!("no matching event from {waiting_for}"))
        .expect("client events")
}

/// Waits for an event from `env` that `pick` accepts.
fn expect<T>(
    client: &ClientHandle,
    env: &str,
    mut pick: impl FnMut(&Event) -> Option<T>,
) -> T {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (from, event) = next_event(client, deadline, env);
        if from.as_str() == env
            && let Some(value) = pick(&event)
        {
            return value;
        }
    }
}

/// Waits until every one of `envs` sent an event `pick` accepts, in any order.
fn expect_each(client: &ClientHandle, envs: &[&str], pick: impl Fn(&Event) -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut missing: Vec<&str> = envs.to_vec();
    while !missing.is_empty() {
        let (from, event) = next_event(client, deadline, &missing.join(", "));
        if pick(&event) {
            missing.retain(|env| *env != from.as_str());
        }
    }
}

#[test]
fn pairing_spends_the_code_for_a_saved_route() {
    let rt = runtime();
    let fake = rt.block_on(fake("env-box", "Box", "p", vec![]));
    let http = super::server_http();
    let saved = rt
        .block_on(pair(&http, &fake.http_base, "GOODCODE", None, None))
        .unwrap();
    assert_eq!(saved.environment_id, "env-box");
    assert_eq!(saved.label, "Box");
    let SavedRoute::Bearer { token, connection_id, http_base_url, .. } = &saved.routes[0] else {
        panic!("a direct route");
    };
    assert_eq!(token, "tok-1");
    assert_eq!(http_base_url, &fake.http_base);
    assert!(connection_id.starts_with("bearer:env-box:http://127.0.0.1:"));
    assert_eq!(saved.descriptor.as_ref().unwrap()["serverVersion"], "9.9.9");

    let wrong = rt.block_on(pair(&http, &fake.http_base, "BADCODE", None, None));
    assert_eq!(wrong.unwrap_err(), "The pairing code is invalid or has expired.");
    // A link that reaches another machine is refused before its code is spent.
    let other = rt.block_on(pair(&http, &fake.http_base, "GOODCODE", Some("env-other"), None));
    assert!(other.unwrap_err().contains("a different machine"));
    // A pasted pairing link carries both fields.
    let link = format!("{}pair#token=GOODCODE", fake.http_base);
    assert!(rt.block_on(pair(&http, &link, "", None, None)).is_ok());
}

#[test]
fn a_saved_environment_connects_and_serves_calls() {
    let rt = runtime();
    let fake = rt.block_on(fake("env-box", "Box", "p", vec!["t1"]));
    let client = start_with(false, EnvId::new("env-box"));
    client.connect(&saved(&fake, "env-box", "tok-1"));
    expect(&client, "env-box", |e| matches!(e, Event::Descriptor(_)).then_some(()));
    let config = expect(&client, "env-box", |e| match e {
        Event::Config(item) => Some(item.clone()),
        _ => None,
    });
    assert_eq!(config["config"]["environment"]["label"], "Box");
    let state = expect(&client, "env-box", |e| match e {
        Event::State(state) if state.phase == SupervisorPhase::Connected => Some(state.clone()),
        _ => None,
    });
    assert_eq!(state.active_route.as_deref(), Some("bearer:env-box:x"));
    let shell = expect(&client, "env-box", |e| match e {
        Event::Shell(item) => Some(item.clone()),
        _ => None,
    });
    assert_eq!(shell["snapshot"]["threads"][0]["id"], "t1");
    let reply = client.call_with_reply("server.getConfig", json!({}));
    assert_eq!(reply.recv_blocking().unwrap().unwrap()["from"], "env-box");
    // The socket names how it was reached and carries the ticket.
    let socket = auth::socket_url_via(&fake.ws_base, "tick", "direct");
    assert!(socket.contains("/ws?wsTicket=tick&"));
    assert!(socket.contains("connectionMethod=direct"));
    drop(rt);
}

#[test]
fn commands_follow_the_environment_that_listed_their_thread() {
    let rt = runtime();
    let a = rt.block_on(fake("env-a", "A", "pa", vec!["ta"]));
    let b = rt.block_on(fake("env-b", "B", "pb", vec!["tb"]));
    let client = start_with(false, EnvId::new("env-a"));
    client.connect(&saved(&a, "env-a", "tok-1"));
    client.connect(&saved(&b, "env-b", "tok-1"));
    expect_each(&client, &["env-a", "env-b"], |e| matches!(e, Event::Shell(_)));
    let (env_a, env_b) = (EnvId::new("env-a"), EnvId::new("env-b"));
    // Stores records the non-default environments' rows as their shells arrive.
    client.own(&env_b, ["tb".to_owned(), "pb".to_owned()]);
    assert_eq!(client.route(Some(&json!({"threadId": "tb"}))), env_b);
    assert_eq!(client.route(Some(&json!({"threadId": "ta"}))), env_a);
    assert_eq!(client.route(Some(&json!({"cwd": "/srv"}))), env_a);
    client.set_view(Some(&env_b));
    assert_eq!(client.route(Some(&json!({"cwd": "/srv"}))), env_b, "the view's environment");
    assert_eq!(client.route(Some(&json!({"threadId": "ta"}))), env_a, "a named thread wins");
    // A launch in B's project makes its new thread B's before B's shell lists it.
    let launch = json!({"type": "thread.create", "projectId": "pb", "threadId": "t-new"});
    let reply = client.call_with_reply("orchestration.dispatchCommand", launch);
    assert_eq!(reply.recv_blocking().unwrap().unwrap()["from"], "env-b");
    assert_eq!(client.owner_of("t-new"), env_b);
    let dispatched = |fake: &Fake| {
        fake.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(tag, _)| tag == "orchestration.dispatchCommand")
            .count()
    };
    assert_eq!((dispatched(&a), dispatched(&b)), (0, 1));
    // The open thread's stream runs only where the thread is.
    client.open_thread(Some("tb"));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !b.calls.lock().unwrap().iter().any(|(tag, _)| tag == "orchestration.subscribeThread") {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!a.calls.lock().unwrap().iter().any(|(tag, _)| tag == "orchestration.subscribeThread"));
    client.disconnect(&env_b);
    // A switched-off environment's thread is refused, not sent to another machine.
    assert_eq!(client.route(Some(&json!({"threadId": "tb"}))), env_b);
    let refused = client.call_with_reply("orchestration.dispatchCommand", json!({"threadId": "tb"}));
    assert_eq!(refused.recv_blocking().unwrap().unwrap_err(), "Not connected");
    client.forget(&env_b);
    assert_eq!(client.route(Some(&json!({"threadId": "tb"}))), env_a);
    drop(rt);
}

#[test]
fn a_revoked_session_blocks_until_retried() {
    let rt = runtime();
    let fake = rt.block_on(fake("env-box", "Box", "p", vec![]));
    fake.accept.store(false, std::sync::atomic::Ordering::Relaxed);
    let client = start_with(false, EnvId::new("env-box"));
    client.connect(&saved(&fake, "env-box", "tok-1"));
    let blocked = expect(&client, "env-box", |e| match e {
        Event::State(state) if state.phase == SupervisorPhase::Blocked => Some(state.clone()),
        _ => None,
    });
    let failure = blocked.last_failure.unwrap();
    assert_eq!(failure.reason, Reason::Authentication);
    assert_eq!(blocked.refused_routes, vec!["bearer:env-box:x".to_owned()]);
    // Approved again on the host, a retry connects at once.
    fake.accept.store(true, std::sync::atomic::Ordering::Relaxed);
    client.retry(&EnvId::new("env-box"));
    let connected = expect(&client, "env-box", |e| match e {
        Event::State(state) if state.phase == SupervisorPhase::Connected => Some(state.clone()),
        _ => None,
    });
    assert!(connected.refused_routes.is_empty());
    drop(rt);
}

#[test]
fn an_unreachable_environment_backs_off_and_retries() {
    let rt = runtime();
    // Bound and closed again: nothing answers there.
    let port = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    });
    let dead = Fake {
        http_base: format!("http://127.0.0.1:{port}/"),
        ws_base: format!("ws://127.0.0.1:{port}/"),
        calls: Arc::default(),
        accept: Arc::default(),
        pages: Arc::default(),
    };
    let client = start_with(false, EnvId::new("env-gone"));
    client.connect(&saved(&dead, "env-gone", "tok-1"));
    let backoff = expect(&client, "env-gone", |e| match e {
        Event::State(state) if state.phase == SupervisorPhase::Backoff => Some(state.clone()),
        _ => None,
    });
    let failure = backoff.last_failure.unwrap();
    assert!(!failure.blocked);
    assert_eq!(failure.reason, Reason::Network);
    let wait = backoff.retry_at.unwrap() - auth::now_ms() as i64;
    assert!((0..=2_100).contains(&wait), "the first retry waits 1-2s, not {wait}ms");
    client.retry(&EnvId::new("env-gone"));
    let next = expect(&client, "env-gone", |e| match e {
        Event::State(state) if state.phase == SupervisorPhase::Connecting => Some(state.attempt),
        _ => None,
    });
    assert_eq!(next, 2);
    // A relay-only environment cannot be dialled without a T3 Connect sign-in.
    let mut relay = saved(&dead, "env-relay", "");
    relay.routes = vec![SavedRoute::Relay];
    client.connect(&relay);
    let blocked = expect(&client, "env-relay", |e| match e {
        Event::State(state) if state.phase == SupervisorPhase::Blocked => Some(state.clone()),
        _ => None,
    });
    assert_eq!(blocked.last_failure.unwrap().reason, Reason::SignedOut);
    drop(rt);
}

#[test]
fn a_thread_opens_on_a_bounded_window_and_resumes_where_it_was() {
    let rt = runtime();
    let fake = rt.block_on(fake("env-box", "Box", "p", vec!["t1"]));
    let client = start_with(false, EnvId::new("env-box"));
    client.connect(&saved(&fake, "env-box", "tok-1"));
    expect(&client, "env-box", |e| matches!(e, Event::Shell(_)).then_some(()));
    client.open_thread(Some("t1"));
    // Once the UI has the stream's last event, the socket drops.
    expect(&client, "env-box", |e| match e {
        Event::Thread { item, .. } if item["sequence"] == 8 => Some(()),
        _ => None,
    });
    let _ = client.call_with_reply("test.dropSocket", json!({}));
    let opens = |fake: &Fake| -> Vec<Value> {
        fake.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(tag, _)| tag == "orchestration.subscribeThread")
            .map(|(_, payload)| payload.clone())
            .collect()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while opens(&fake).len() < 2 {
        assert!(std::time::Instant::now() < deadline, "the stream was not resumed");
        std::thread::sleep(Duration::from_millis(20));
    }
    let opens = opens(&fake);
    // `EnvironmentThreadState`'s input for a cold open: the bounded window, compacted.
    assert_eq!(
        opens[0],
        json!({
            "threadId": "t1",
            "requestCompletionMarker": true,
            "acceptBoundedSnapshot": true,
            "acceptDeferredWork": true,
            "acceptCompactTurnItems": true,
            "acceptCompactIds": true,
            "acceptDedupedBodies": true,
        })
    );
    // The dropped socket's stream resumes after the last event it delivered.
    assert_eq!(opens[1]["afterSequence"], 8);
    assert_eq!(opens[1]["acceptBoundedSnapshot"], true);

    let query = crate::model::history::PageQuery {
        cursor: "c1".into(),
        through_entry_id: None,
        view: None,
    };
    let page = client
        .thread_history_page("t1", &query)
        .recv_blocking()
        .unwrap()
        .unwrap();
    let page = crate::model::history::Page::decode(page);
    assert_eq!(page.items[0]["item"]["id"], "old-1");
    assert_eq!(page.items[0]["sourceThreadId"], "t1");
    assert_eq!(
        fake.pages.lock().unwrap()[0],
        (
            "/api/orchestration/threads/t1/history?cursor=c1&compactIds=1&deferWork=1".to_owned(),
            "2".to_owned()
        )
    );
    drop(rt);
}

#[test]
fn a_trusted_machine_on_the_same_account_takes_a_pull_request_action() {
    use crate::environment::pr_routing::{Permission, Trust};
    let rt = runtime();
    let a = rt.block_on(fake("env-a", "A", "pa", vec![]));
    let b = rt.block_on(fake("env-b", "B", "pb", vec![]));
    let client = start_with(false, EnvId::new("env-a"));
    client.connect(&saved(&a, "env-a", "tok-1"));
    client.connect(&saved(&b, "env-b", "tok-1"));
    expect_each(&client, &["env-a", "env-b"], |e| matches!(e, Event::State(s) if s.phase == SupervisorPhase::Connected));
    let action = json!({"projectId": "pa", "repository": "acme/web", "number": 7, "action": "merge"});
    let tags = |fake: &Fake, tag: &str| fake.calls.lock().unwrap().iter().filter(|(t, _)| t == tag).count();
    // Untrusted, the action stays on the project's own machine.
    let reply = client.call_with_reply("pullRequests.runAction", action.clone());
    assert_eq!(reply.recv_blocking().unwrap().unwrap()["from"], "env-a");
    let trust = |permission, local| Trust { permission, local };
    client.set_pull_request_routing(vec![
        (EnvId::new("env-a"), trust(Permission::ReadWrite, false)),
        (EnvId::new("env-b"), trust(Permission::ReadWrite, true)),
    ]);
    let reply = client.call_with_reply("pullRequests.runAction", action);
    assert_eq!(reply.recv_blocking().unwrap().unwrap()["from"], "env-b", "the local machine acts");
    assert_eq!((tags(&a, "pullRequests.runAction"), tags(&b, "pullRequests.runAction")), (1, 1));
    assert_eq!(tags(&a, "pullRequests.routing"), 1);
    assert_eq!(tags(&b, "pullRequests.routingIdentity"), 1);
    let sent = b.calls.lock().unwrap().iter().find(|(t, _)| t == "pullRequests.runAction").unwrap().1.clone();
    assert_eq!(sent["expectedAccountId"], "123");
    // A switched-off machine takes nothing.
    client.disconnect(&EnvId::new("env-b"));
    let reply = client.call_with_reply("pullRequests.runAction", json!({"projectId": "pa", "repository": "acme/web", "number": 7}));
    assert_eq!(reply.recv_blocking().unwrap().unwrap()["from"], "env-a");
    drop(rt);
}
