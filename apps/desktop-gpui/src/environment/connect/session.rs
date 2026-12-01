//! The T3 Connect sign-in (`cloud/CliTokenManager.ts`, `packages/shared/src/connectAuth.ts`):
//! the hosted `/connect` page in the system browser establishes the Clerk session first, then
//! Clerk's authorize endpoint hands a code to a loopback callback, which is exchanged with PKCE.

use super::store::CloudSession;
use super::{Config, Connect, Identity};
use crate::environment::{Failure, Hop, Reason};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// `CLOUD_CLI_OAUTH_LOOPBACK_PORT`: registered on Clerk's CLI OAuth app.
pub const LOOPBACK_PORT: u16 = 34338;
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const REFRESH_EARLY_MS: i64 = 5 * 60 * 1_000;
const OAUTH_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

/// `makePkceRequest`.
pub fn pkce() -> Pkce {
    let random = |n: usize| -> Vec<u8> { (0..n).map(|_| rand::random::<u8>()).collect() };
    let verifier = B64.encode(random(32));
    let challenge = B64.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()).as_ref());
    Pkce {
        verifier,
        challenge,
        state: B64.encode(random(16)),
    }
}

/// `buildConnectAuthorizeRequestUrl`: through `/connect`, since Clerk's signed-out redirect can
/// lose OAuth query parameters.
pub fn authorize_url(hosted_app_url: &str, state: &str, challenge: &str, port: u16) -> String {
    let hash: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("state", state)
        .append_pair("challenge", challenge)
        .append_pair("port", &port.to_string())
        .finish();
    format!("{}/connect#{hash}", hosted_app_url.trim_end_matches('/'))
}

/// `connectLoopbackRedirectUri`.
pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/callback")
}

#[derive(Debug, PartialEq)]
pub enum Callback {
    Code(String),
    Denied,
    Invalid,
}

/// Reads the callback's request line: `GET /callback?code=…&state=… HTTP/1.1`.
pub fn parse_callback(request: &str, state: &str) -> Callback {
    let Some(target) = request
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("GET "))
        .and_then(|rest| rest.split(' ').next())
    else {
        return Callback::Invalid;
    };
    let Ok(url) = url::Url::parse(&format!("http://127.0.0.1{target}")) else {
        return Callback::Invalid;
    };
    if url.path() != "/callback" {
        return Callback::Invalid;
    }
    let param = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    if param("state").as_deref() != Some(state) {
        return Callback::Invalid;
    }
    match (param("code").filter(|c| !c.is_empty()), param("error")) {
        (Some(code), _) => Callback::Code(code),
        (None, Some(error)) if error == "access_denied" => Callback::Denied,
        _ => Callback::Invalid,
    }
}

const COMPLETE_HTML: &str = r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <meta name="color-scheme" content="light dark" />
    <title>T3 Connect authorization complete</title>
    <style>
      :root { color-scheme: light dark; font-family: ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; background: #f6f7f9; color: #17191f; }
      * { box-sizing: border-box; }
      body { min-height: 100vh; margin: 0; display: grid; place-items: center; padding: 32px 16px; background: radial-gradient(48rem 22rem at 50% -8rem, rgba(47, 119, 235, 0.15), transparent), #f6f7f9; }
      main { width: min(100%, 576px); overflow: hidden; border: 1px solid rgba(23, 25, 31, 0.1); border-radius: 20px; background: rgba(255, 255, 255, 0.94); box-shadow: 0 24px 64px rgba(16, 24, 40, 0.16); }
      .stage { position: relative; height: 96px; overflow: hidden; padding: 22px 24px; color: white; background: radial-gradient(circle at 76% 18%, rgba(136, 204, 255, 0.52), transparent 38%), linear-gradient(135deg, #2468df, #172f82); }
      .brand { margin: 0; font-size: 10px; font-weight: 700; letter-spacing: 0.2em; text-transform: uppercase; color: rgba(255, 255, 255, 0.82); }
      .content { padding: 30px 32px 34px; }
      .eyebrow { margin: 0 0 8px; color: #2866cc; font-size: 10px; font-weight: 700; letter-spacing: 0.18em; text-transform: uppercase; }
      h1 { margin: 0; font-size: clamp(26px, 5vw, 34px); line-height: 1.12; letter-spacing: -0.035em; }
      .description { margin: 12px 0 0; color: #646975; font-size: 15px; line-height: 1.6; }
      @media (prefers-color-scheme: dark) {
        :root { background: #101115; color: #f1f3f7; }
        body { background: radial-gradient(48rem 22rem at 50% -8rem, rgba(55, 102, 210, 0.2), transparent), #101115; }
        main { border-color: rgba(255, 255, 255, 0.1); background: rgba(25, 27, 33, 0.96); }
        .eyebrow { color: #77a8ff; }
        .description { color: #a8adb8; }
      }
    </style>
  </head>
  <body>
    <main>
      <header class="stage"><p class="brand">T3 Code</p></header>
      <section class="content">
        <p class="eyebrow">Browser authorization complete</p>
        <h1>You're connected</h1>
        <p class="description">Return to T3 Code to finish signing in to T3 Connect. You can close this window.</p>
      </section>
    </main>
  </body>
</html>"#;

async fn answer(stream: &mut tokio::net::TcpStream, status: &str, content_type: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Serves the loopback callback until the browser returns with this sign-in's state.
async fn await_callback(listener: tokio::net::TcpListener, state: String) -> Result<String, String> {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            return Err("Could not authorize T3 Connect.".into());
        };
        let mut buffer = vec![0u8; 8192];
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(0);
        let request = String::from_utf8_lossy(&buffer[..read]).to_string();
        match parse_callback(&request, &state) {
            Callback::Code(code) => {
                answer(&mut stream, "200 OK", "text/html", COMPLETE_HTML).await;
                return Ok(code);
            }
            Callback::Denied => {
                answer(&mut stream, "200 OK", "text/plain", "T3 Connect authorization was denied in the browser.").await;
                return Err("T3 Connect authorization was denied in the browser.".into());
            }
            Callback::Invalid => {
                answer(&mut stream, "400 Bad Request", "text/plain", "Invalid T3 Connect authorization callback.").await;
            }
        }
    }
}

/// The `sub` and the most readable name of a signed-in user, from an OIDC token's claims.
fn claims(jwt: &str) -> Option<Value> {
    let payload = jwt.split('.').nth(1)?;
    serde_json::from_slice(&B64.decode(payload.trim_end_matches('=')).ok()?).ok()
}

fn identity_of(claims: &Value) -> Option<String> {
    ["email", "preferred_username", "sub"]
        .into_iter()
        .filter_map(|key| claims.get(key).and_then(Value::as_str))
        .find(|value| !value.is_empty())
        .map(str::to_owned)
}

struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    expires_in: i64,
}

/// What a token request that failed says, and whether the sign-in is gone for good.
#[derive(Debug)]
pub struct TokenError {
    pub message: String,
    pub requires_login: bool,
}

async fn token_request(http: &reqwest::Client, config: &Config, form: &[(&str, &str)]) -> Result<TokenResponse, TokenError> {
    let response = http
        .post(format!("{}/oauth/token", config.clerk_url))
        .form(form)
        .timeout(OAUTH_REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|error| TokenError {
            message: format!("Could not refresh the T3 Connect sign-in: {error}"),
            requires_login: false,
        })?;
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        // `isPermanentRefreshStatus`.
        let requires_login = (400..500).contains(&status) && status != 408 && status != 429;
        let code = body.get("error").and_then(Value::as_str);
        return Err(TokenError {
            message: match code {
                Some(code) => format!("Could not refresh the T3 Connect sign-in (OAuth error: {code})."),
                None => "Could not refresh the T3 Connect sign-in.".into(),
            },
            requires_login,
        });
    }
    let text = |key: &str| body.get(key).and_then(Value::as_str).map(str::to_owned);
    Ok(TokenResponse {
        access_token: text("access_token").ok_or_else(|| TokenError {
            message: "T3 Connect sent no access token.".into(),
            requires_login: false,
        })?,
        refresh_token: text("refresh_token"),
        id_token: text("id_token"),
        expires_in: body.get("expires_in").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// The account a token belongs to: the ID token's subject, else Clerk's userinfo.
async fn account(http: &reqwest::Client, config: &Config, token: &TokenResponse) -> Option<(String, Option<String>)> {
    if let Some(claims) = token.id_token.as_deref().and_then(claims)
        && let Some(sub) = claims.get("sub").and_then(Value::as_str)
    {
        return Some((sub.to_owned(), identity_of(&claims)));
    }
    if let Some(claims) = claims(&token.access_token)
        && let Some(sub) = claims.get("sub").and_then(Value::as_str)
    {
        return Some((sub.to_owned(), identity_of(&claims)));
    }
    let info: Value = http
        .get(format!("{}/oauth/userinfo", config.clerk_url))
        .bearer_auth(&token.access_token)
        .timeout(OAUTH_REQUEST_TIMEOUT)
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let sub = info.get("sub").and_then(Value::as_str)?.to_owned();
    Some((sub, identity_of(&info)))
}

/// Signs in: opens the hosted page with `open`, waits for the callback, and keeps the tokens.
/// `cancel` ends the wait.
pub async fn sign_in(
    connect: &Connect,
    http: &reqwest::Client,
    open: impl FnOnce(String),
    cancel: async_channel::Receiver<()>,
) -> Result<Identity, String> {
    let config = connect
        .config
        .clone()
        .ok_or_else(|| crate::i18n::t("T3 Connect is not available in this build."))?;
    let request = pkce();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", LOOPBACK_PORT))
        .await
        .map_err(|_| {
            format!("Could not listen for the T3 Connect sign-in on port {LOOPBACK_PORT}. Finish or cancel the other sign-in, then try again.")
        })?;
    open(authorize_url(&config.hosted_app_url, &request.state, &request.challenge, LOOPBACK_PORT));
    let code = tokio::select! {
        result = tokio::time::timeout(CALLBACK_TIMEOUT, await_callback(listener, request.state.clone())) => {
            result.map_err(|_| "Timed out waiting for T3 Connect authorization.".to_owned())??
        }
        _ = cancel.recv() => return Err(String::new()),
    };
    let redirect = redirect_uri(LOOPBACK_PORT);
    let token = token_request(
        http,
        &config,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("client_id", &config.client_id),
            ("code_verifier", &request.verifier),
        ],
    )
    .await
    .map_err(|_| "Could not authorize T3 Connect.".to_owned())?;
    let (account_id, identity) = account(http, &config, &token)
        .await
        .ok_or_else(|| "Could not authorize T3 Connect.".to_owned())?;
    let session = CloudSession {
        access_token: token.access_token,
        refresh_token: token.refresh_token.unwrap_or_default(),
        expires_at_epoch_ms: crate::auth::now_ms() as i64 + token.expires_in * 1_000,
        account_id: account_id.clone(),
        identity: identity.clone(),
    };
    connect.update(|d| {
        // Another account's tokens never serve this one.
        if d.session.as_ref().is_some_and(|s| s.account_id != account_id) {
            d.sign_out();
        }
        d.session = Some(session);
    });
    Ok(Identity {
        account_id,
        label: identity,
    })
}

/// `sessionChanged` / the signed-out state a relay route waits in.
pub fn signed_out() -> Failure {
    Failure::blocked(Reason::SignedOut, "Sign in to T3 Connect to reach this environment.").at(Hop::Relay)
}

/// The Clerk token relay calls send, refreshed when it is within five minutes of expiry. A
/// refresh Clerk refuses for good signs this device out; `on_signed_out` is told.
pub async fn clerk_token(connect: &Connect, http: &reqwest::Client) -> Result<(String, String), Failure> {
    let fresh = |session: &CloudSession| {
        session.expires_at_epoch_ms - REFRESH_EARLY_MS > crate::auth::now_ms() as i64
    };
    let current = connect.read(|d| d.session.clone()).ok_or_else(signed_out)?;
    if fresh(&current) {
        return Ok((current.access_token, current.account_id));
    }
    let _guard = connect.refresh.lock().await;
    let current = connect.read(|d| d.session.clone()).ok_or_else(signed_out)?;
    if fresh(&current) {
        return Ok((current.access_token, current.account_id));
    }
    let Some(config) = connect.config.clone() else {
        return Err(signed_out());
    };
    let refreshed = token_request(
        http,
        &config,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &current.refresh_token),
            ("client_id", &config.client_id),
        ],
    )
    .await;
    match refreshed {
        Ok(token) => {
            let identity = token
                .id_token
                .as_deref()
                .and_then(claims)
                .as_ref()
                .and_then(identity_of)
                .or(current.identity.clone());
            let session = CloudSession {
                access_token: token.access_token.clone(),
                refresh_token: token.refresh_token.unwrap_or(current.refresh_token),
                expires_at_epoch_ms: crate::auth::now_ms() as i64 + token.expires_in * 1_000,
                account_id: current.account_id.clone(),
                identity,
            };
            connect.update(|d| d.session = Some(session));
            Ok((token.access_token, current.account_id))
        }
        Err(error) if error.requires_login => {
            connect.update(|d| d.sign_out());
            connect.notify();
            Err(signed_out())
        }
        Err(error) => Err(Failure::transient(Reason::RelayUnavailable, error.message).at(Hop::Relay)),
    }
}

/// Signs this device out of T3 Connect.
pub fn sign_out(connect: &Connect) {
    connect.update(|d| d.sign_out());
    connect.notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_authorize_url_carries_its_request_in_the_fragment() {
        let url = authorize_url("https://app.t3.codes", "st/ate", "chal", 34338);
        assert_eq!(url, "https://app.t3.codes/connect#state=st%2Fate&challenge=chal&port=34338");
        assert_eq!(redirect_uri(34338), "http://127.0.0.1:34338/callback");
        let request = pkce();
        assert_eq!(request.verifier.len(), 43);
        assert_eq!(request.challenge.len(), 43);
        assert_ne!(request.verifier, request.challenge);
    }

    #[test]
    fn only_this_sign_ins_callback_is_taken() {
        let ok = "GET /callback?code=abc&state=s1 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
        assert_eq!(parse_callback(ok, "s1"), Callback::Code("abc".into()));
        assert_eq!(parse_callback(ok, "s2"), Callback::Invalid);
        assert_eq!(parse_callback("GET /favicon.ico HTTP/1.1\r\n", "s1"), Callback::Invalid);
        assert_eq!(
            parse_callback("GET /callback?error=access_denied&state=s1 HTTP/1.1\r\n", "s1"),
            Callback::Denied
        );
        assert_eq!(parse_callback("POST /callback?code=a&state=s1 HTTP/1.1\r\n", "s1"), Callback::Invalid);
    }

    #[test]
    fn identities_prefer_an_email() {
        let token = format!(
            "x.{}.y",
            B64.encode(r#"{"sub":"user_1","email":"me@example.com"}"#)
        );
        let claims = claims(&token).unwrap();
        assert_eq!(identity_of(&claims).as_deref(), Some("me@example.com"));
        assert_eq!(claims["sub"], "user_1");
    }
}
