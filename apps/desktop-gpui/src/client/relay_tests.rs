//! A saved environment reached through T3 Connect, against a fake relay and a fake environment
//! that check every DPoP proof the way the real ones do: the relay mints a bootstrap credential
//! for this device's key, the environment trades it for a key-bound session, and the socket
//! opens with a key-bound ticket and its upgrade proof.

use super::*;
use crate::environment::connect::store::{CloudSession, Document};
use crate::environment::connect::{Config, Connect};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

async fn read(stream: &mut tokio::net::TcpStream) -> Option<Request> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let end = loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    while buffer.len() < end + length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..n]);
    }
    Some(Request {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&buffer[end..]).to_string(),
    })
}

async fn respond(stream: &mut tokio::net::TcpStream, status: u16, body: Value) {
    let body = body.to_string();
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The claims of a proof whose signature verifies against the key in its header.
fn verified_proof(proof: &str) -> Option<Value> {
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let parts: Vec<&str> = proof.split('.').collect();
    let header: Value = serde_json::from_slice(&b64.decode(parts.first()?).ok()?).ok()?;
    let payload: Value = serde_json::from_slice(&b64.decode(parts.get(1)?).ok()?).ok()?;
    let mut point = vec![4u8];
    point.extend(b64.decode(header.pointer("/jwk/x")?.as_str()?).ok()?);
    point.extend(b64.decode(header.pointer("/jwk/y")?.as_str()?).ok()?);
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &point)
        .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &b64.decode(parts.get(2)?).ok()?)
        .ok()?;
    Some(payload)
}

fn ath(token: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(ring::digest::digest(&ring::digest::SHA256, token.as_bytes()).as_ref())
}

/// Whether the request carries a valid proof for its own method and URL, bound to `token`.
fn proves(request: &Request, base: &str, token: Option<&str>) -> bool {
    let Some(claims) = request.headers.get("dpop").and_then(|p| verified_proof(p)) else {
        return false;
    };
    claims["htm"] == request.method
        && claims["htu"] == format!("{}{}", base.trim_end_matches('/'), request.path.split('?').next().unwrap_or(""))
        && token.is_none_or(|token| claims["ath"] == ath(token))
}

struct Fakes {
    relay_url: String,
    /// Environment token requests the host held for approval before admitting the device.
    pending: Arc<AtomicUsize>,
    calls: Arc<Mutex<Vec<String>>>,
}

async fn fakes(hold_for_approval: usize) -> Fakes {
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let env_http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let env_ws = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_url = format!("http://{}", relay.local_addr().unwrap());
    let env_base = format!("http://{}/", env_http.local_addr().unwrap());
    let ws_base = format!("ws://{}/", env_ws.local_addr().unwrap());
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let pending = Arc::new(AtomicUsize::new(hold_for_approval));
    {
        let (calls, relay_url, env_base, ws_base) = (calls.clone(), relay_url.clone(), env_base.clone(), ws_base.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = relay.accept().await {
                let (calls, relay_url, env_base, ws_base) = (calls.clone(), relay_url.clone(), env_base.clone(), ws_base.clone());
                tokio::spawn(async move {
                    let Some(request) = read(&mut stream).await else { return };
                    calls.lock().unwrap().push(format!("relay {} {}", request.method, request.path));
                    match request.path.as_str() {
                        "/v1/client/dpop-token" if proves(&request, &relay_url, None) && request.body.contains("subject_token=clerk-token") => {
                            let scope = url::form_urlencoded::parse(request.body.as_bytes())
                                .find(|(k, _)| k == "scope")
                                .map(|(_, v)| v.into_owned())
                                .unwrap_or_default();
                            respond(&mut stream, 200, json!({"access_token": "relay-at", "issued_token_type": "urn:ietf:params:oauth:token-type:access_token", "token_type": "DPoP", "expires_in": 600, "scope": scope})).await
                        }
                        "/v1/environments/env-r/connect"
                            if request.headers.get("authorization").map(String::as_str) == Some("DPoP relay-at")
                                && proves(&request, &relay_url, Some("relay-at")) =>
                        {
                            respond(&mut stream, 200, json!({"environmentId": "env-r", "endpoint": {"httpBaseUrl": env_base, "wsBaseUrl": ws_base, "providerKind": "cloudflare"}, "credential": "boot-1", "expiresAt": "x"})).await
                        }
                        _ => respond(&mut stream, 401, json!({"_tag": "RelayAuthInvalidError", "code": "auth_invalid", "reason": "invalid_dpop", "traceId": "r1"})).await,
                    }
                });
            }
        });
    }
    {
        let (calls, env_base, pending) = (calls.clone(), env_base.clone(), pending.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = env_http.accept().await {
                let (calls, env_base, pending) = (calls.clone(), env_base.clone(), pending.clone());
                tokio::spawn(async move {
                    let Some(request) = read(&mut stream).await else { return };
                    calls.lock().unwrap().push(format!("env {} {}", request.method, request.path));
                    match (request.method.as_str(), request.path.as_str()) {
                        ("GET", "/.well-known/t3/environment") => {
                            respond(&mut stream, 200, json!({"environmentId": "env-r", "label": "Mac mini", "orchestrationProtocolVersion": 2, "capabilities": {}})).await
                        }
                        ("POST", "/oauth/token") if proves(&request, &env_base, None) && request.body.contains("subject_token=boot-1") => {
                            if pending.load(Ordering::SeqCst) > 0 {
                                pending.fetch_sub(1, Ordering::SeqCst);
                                respond(&mut stream, 403, json!({"_tag": "EnvironmentConnectApprovalPendingError", "code": "connect_approval_pending", "traceId": "e1"})).await
                            } else {
                                respond(&mut stream, 200, json!({"access_token": "env-at", "token_type": "DPoP", "expires_in": 3600})).await
                            }
                        }
                        ("POST", "/api/auth/websocket-ticket/rpc")
                            if request.headers.get("authorization").map(String::as_str) == Some("DPoP env-at")
                                && proves(&request, &env_base, Some("env-at")) =>
                        {
                            respond(&mut stream, 200, json!({"ticket": "tick-r"})).await
                        }
                        _ => respond(&mut stream, 401, json!({"code": "auth_invalid", "reason": "invalid_credential", "traceId": "e2"})).await,
                    }
                });
            }
        });
    }
    {
        let calls = calls.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = env_ws.accept().await {
                let calls = calls.clone();
                tokio::spawn(async move {
                    let upgrade = Arc::new(Mutex::new(String::new()));
                    let seen = upgrade.clone();
                    let Ok(socket) = tokio_tungstenite::accept_hdr_async(stream, Upgrade(seen)).await else { return };
                    let uri = upgrade.lock().unwrap().clone();
                    calls.lock().unwrap().push(format!("socket {uri}"));
                    let (mut sink, mut source) = socket.split();
                    while let Some(Ok(Message::Text(text))) = source.next().await {
                        let Ok(message) = serde_json::from_str::<Value>(&text) else { continue };
                        if message["_tag"] != "Request" {
                            continue;
                        }
                        let request_id = message["id"].clone();
                        let reply = match message["tag"].as_str().unwrap_or_default() {
                            "subscribeServerConfig" => json!({"_tag": "Chunk", "requestId": request_id, "values": [{
                                "type": "snapshot",
                                "config": {
                                    "environment": {"environmentId": "env-r", "label": "Mac mini"},
                                    "settings": {}, "keybindings": [], "providers": [],
                                    "directEndpoints": [{"kind": "lan", "httpBaseUrl": "http://192.168.1.10:3773/"}],
                                },
                            }]}),
                            "orchestration.subscribeShell" => json!({"_tag": "Chunk", "requestId": request_id, "values": [{
                                "kind": "snapshot", "snapshot": {"snapshotSequence": 1, "projects": [], "threads": []},
                            }]}),
                            _ => json!({"_tag": "Exit", "requestId": request_id, "exit": {"_tag": "Success", "value": {}}}),
                        };
                        if sink.send(Message::text(reply.to_string())).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
    }
    Fakes {
        relay_url,
        pending,
        calls,
    }
}

/// Records the upgrade request's URI.
struct Upgrade(Arc<Mutex<String>>);

impl tokio_tungstenite::tungstenite::handshake::server::Callback for Upgrade {
    fn on_request(
        self,
        request: &tokio_tungstenite::tungstenite::handshake::server::Request,
        response: tokio_tungstenite::tungstenite::handshake::server::Response,
    ) -> Result<
        tokio_tungstenite::tungstenite::handshake::server::Response,
        tokio_tungstenite::tungstenite::handshake::server::ErrorResponse,
    > {
        *self.0.lock().unwrap() = request.uri().to_string();
        Ok(response)
    }
}

fn connect_for(relay_url: &str) -> Arc<Connect> {
    Arc::new(Connect::new(
        Document {
            session: Some(CloudSession {
                access_token: "clerk-token".into(),
                refresh_token: "refresh".into(),
                expires_at_epoch_ms: auth::now_ms() as i64 + 3_600_000,
                account_id: "user_1".into(),
                identity: Some("me@example.com".into()),
            }),
            ..Default::default()
        },
        None,
        Some(Config {
            relay_url: relay_url.to_owned(),
            clerk_url: "http://127.0.0.1:9".into(),
            client_id: "cli".into(),
            hosted_app_url: "http://localhost:1".into(),
        }),
    ))
}

fn relay_environment() -> SavedEnvironment {
    SavedEnvironment {
        environment_id: "env-r".into(),
        label: "Mac mini".into(),
        routes: vec![SavedRoute::Relay],
        enabled: true,
        descriptor: None,
    }
}

fn next(client: &ClientHandle, pick: impl Fn(&Event) -> bool) -> Event {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let timer = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let (env, event) = timer
            .block_on(async { tokio::time::timeout(left, client.events.recv()).await })
            .expect("an event in time")
            .expect("client events");
        if env.as_str() == "env-r" && pick(&event) {
            return event;
        }
    }
}

#[test]
fn a_t3_connect_route_connects_with_a_key_bound_session() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let fakes = rt.block_on(fakes(0));
    let connect = connect_for(&fakes.relay_url);
    let client = start_with_connect(false, EnvId::new("env-r"), connect.clone());
    client.connect(&relay_environment());
    // The first config reports the addresses the host answers on, for learned routes.
    let Event::DirectEndpoints { route, reported } = next(&client, |e| matches!(e, Event::DirectEndpoints { .. })) else {
        unreachable!()
    };
    assert_eq!(route, "relay");
    assert_eq!(reported[0].http_base_url, "http://192.168.1.10:3773/");
    let Event::State(state) = next(&client, |e| matches!(e, Event::State(s) if s.phase == SupervisorPhase::Connected)) else {
        unreachable!()
    };
    assert_eq!(state.active_route.as_deref(), Some("relay"));
    let calls = fakes.calls.lock().unwrap().clone();
    let socket = calls.iter().find(|c| c.starts_with("socket ")).expect("the socket opened");
    assert!(socket.contains("wsTicket=tick-r"));
    assert!(socket.contains("dpop="), "the upgrade carries its proof");
    assert!(socket.contains("connectionMethod=relay"));
    // The session is kept for the next connect, bound to this account and key.
    let token = connect.read(|d| d.environment_token("env-r").cloned()).unwrap();
    assert_eq!(token.access_token, "env-at");
    assert_eq!(token.account_id, "user_1");
    assert_eq!(token.dpop_thumbprint, connect.key().unwrap().thumbprint());
    drop(rt);
}

#[test]
fn a_device_waits_for_approval_and_shows_its_code() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let fakes = rt.block_on(fakes(1));
    let connect = connect_for(&fakes.relay_url);
    let client = start_with_connect(false, EnvId::new("env-r"), connect.clone());
    client.connect(&relay_environment());
    let Event::State(waiting) = next(&client, |e| matches!(e, Event::State(s) if s.phase == SupervisorPhase::Backoff)) else {
        unreachable!()
    };
    assert!(waiting.awaiting_approval());
    let failure = waiting.last_failure.unwrap();
    let code = crate::environment::connect::dpop::verification_code(connect.key().unwrap().thumbprint());
    assert_eq!(failure.verification_code.as_deref(), Some(code.as_str()));
    assert_eq!(failure.detail, format!("Approve this device on Mac mini. It shows code {code}."));
    // Approved on the host, the next try (four seconds later) connects.
    assert_eq!(fakes.pending.load(Ordering::SeqCst), 0);
    client.retry(&EnvId::new("env-r"));
    next(&client, |e| matches!(e, Event::State(s) if s.phase == SupervisorPhase::Connected));
    drop(rt);
}

#[test]
fn signed_out_a_t3_connect_route_waits_for_a_sign_in() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let fakes = rt.block_on(fakes(0));
    let connect = connect_for(&fakes.relay_url);
    connect.update(|d| d.sign_out());
    let client = start_with_connect(false, EnvId::new("env-r"), connect);
    client.connect(&relay_environment());
    let Event::State(blocked) = next(&client, |e| matches!(e, Event::State(s) if s.phase == SupervisorPhase::Blocked)) else {
        unreachable!()
    };
    assert_eq!(blocked.last_failure.unwrap().reason, Reason::SignedOut);
    assert!(fakes.calls.lock().unwrap().is_empty(), "nothing is asked without a sign-in");
    drop(rt);
}
