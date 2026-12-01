//! Pairing input: a host and pairing code, or a pairing link that carries both
//! (`packages/shared/src/remote.ts`, `parsePairingUrlFields` in `ConnectionsSettings.logic.ts`).

use url::Url;

pub const RELAY_ROUTE_ID: &str = "relay";

/// `ResolvedRemotePairingTarget`.
#[derive(Debug, PartialEq)]
pub struct PairingTarget {
    pub credential: String,
    pub http_base_url: String,
    pub ws_base_url: String,
}

fn has_scheme(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once("://") else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// The pairing token a link carries in its `#token=` fragment or `?token=` query.
fn token(url: &Url) -> Option<String> {
    let from_pairs = |pairs: url::form_urlencoded::Parse<'_>| {
        pairs
            .filter(|(key, _)| key == "token")
            .map(|(_, value)| value.trim().to_owned())
            .find(|value| !value.is_empty())
    };
    url.fragment()
        .and_then(|fragment| from_pairs(url::form_urlencoded::parse(fragment.as_bytes())))
        .or_else(|| from_pairs(url.query_pairs()))
}

/// `readHostedPairingRequest`: `https://app.t3.codes/pair?host=…#token=…`.
fn hosted(url: &Url) -> Option<(String, String)> {
    let host = url
        .query_pairs()
        .find(|(key, _)| key == "host")
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty())?;
    Some((host, token(url)?))
}

/// `parsePairingUrlFields`: a pasted pairing link fills both fields.
pub fn parse_pairing_url_fields(input: &str) -> Option<(String, String)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let url_like = if has_scheme(trimmed) {
        trimmed.to_owned()
    } else if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        format!("https://{trimmed}")
    };
    let url = Url::parse(&url_like).ok()?;
    if let Some(request) = hosted(&url) {
        return Some(request);
    }
    let code = token(&url)?;
    Some((url.origin().ascii_serialization(), code))
}

fn normalize_base(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a backend URL.".into());
    }
    let without_slashes = trimmed.trim_start_matches('/');
    let input = if has_scheme(without_slashes) {
        without_slashes.to_owned()
    } else {
        format!("https://{without_slashes}")
    };
    let mut url = Url::parse(&input).map_err(|_| "Backend URL is invalid.".to_owned())?;
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") || url.host_str().is_none() {
        return Err("Backend URL is invalid.".into());
    }
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

fn with_scheme(url: &Url, secure: &str, plain: &str) -> String {
    let mut next = url.clone();
    let scheme = if matches!(url.scheme(), "https" | "wss") {
        secure
    } else {
        plain
    };
    // `set_scheme` refuses to move between special schemes only for `file`; these all allow it.
    let _ = next.set_scheme(scheme);
    next.to_string()
}

/// `resolveRemotePairingTarget` for the two fields (a link in the host field wins).
pub fn resolve_pairing_target(host: &str, pairing_code: &str) -> Result<PairingTarget, String> {
    let (host, code) = match parse_pairing_url_fields(host) {
        Some(fields) => fields,
        None => {
            let host = host.trim();
            if host.is_empty() {
                return Err(crate::i18n::t("Enter a backend host."));
            }
            let code = pairing_code.trim();
            if code.is_empty() {
                return Err(crate::i18n::t("Enter a pairing code."));
            }
            (host.to_owned(), code.to_owned())
        }
    };
    let base = normalize_base(&host)?;
    Ok(PairingTarget {
        credential: code,
        http_base_url: with_scheme(&base, "https", "http"),
        ws_base_url: with_scheme(&base, "wss", "ws"),
    })
}

/// `bearerConnectionId`: one credential per environment and origin.
pub fn bearer_connection_id(environment_id: &str, http_base_url: &str) -> String {
    let origin = Url::parse(http_base_url)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_else(|_| http_base_url.trim_end_matches('/').to_owned());
    format!("bearer:{environment_id}:{origin}")
}

/// `environmentEndpointUrl`: `path` on the environment's origin.
pub fn endpoint_url(http_base_url: &str, path: &str) -> String {
    match Url::parse(http_base_url) {
        Ok(mut url) => {
            let (path, query) = match path.split_once('?') {
                Some((path, query)) => (path, Some(query)),
                None => (path, None),
            };
            url.set_path(path);
            url.set_query(query);
            url.set_fragment(None);
            url.to_string()
        }
        Err(_) => format!("{}{path}", http_base_url.trim_end_matches('/')),
    }
}

/// `rpcSocketUrl`: a bare origin speaks RPC on `/ws`; a base with a path keeps it.
pub fn rpc_socket_base(ws_base_url: &str) -> String {
    match Url::parse(ws_base_url) {
        Ok(mut url) => {
            if url.path().is_empty() || url.path() == "/" {
                url.set_path("/ws");
            }
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        }
        Err(_) => format!("{}/ws", ws_base_url.trim_end_matches('/')),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_link_fills_both_fields() {
        assert_eq!(
            parse_pairing_url_fields("https://box.example.com:3773/pair#token=ABC"),
            Some(("https://box.example.com:3773".into(), "ABC".into()))
        );
        assert_eq!(
            parse_pairing_url_fields("192.168.1.4:3773/?token=XYZ"),
            Some(("https://192.168.1.4:3773".into(), "XYZ".into()))
        );
        assert_eq!(
            parse_pairing_url_fields(
                "https://app.t3.codes/pair?host=http%3A%2F%2F10.0.0.2%3A3773&label=Box#token=Q"
            ),
            Some(("http://10.0.0.2:3773".into(), "Q".into()))
        );
        assert_eq!(parse_pairing_url_fields("box.example.com"), None);
        assert_eq!(parse_pairing_url_fields("  "), None);
    }

    #[test]
    fn targets_normalize_to_origins() {
        let target = resolve_pairing_target("http://192.168.1.4:3773/some/path?x=1", "CODE").unwrap();
        assert_eq!(target.http_base_url, "http://192.168.1.4:3773/");
        assert_eq!(target.ws_base_url, "ws://192.168.1.4:3773/");
        assert_eq!(target.credential, "CODE");
        let secure = resolve_pairing_target("box.example.com", " C ").unwrap();
        assert_eq!(secure.http_base_url, "https://box.example.com/");
        assert_eq!(secure.ws_base_url, "wss://box.example.com/");
        assert_eq!(resolve_pairing_target("", "C").unwrap_err(), "Enter a backend host.");
        assert_eq!(resolve_pairing_target("box", "").unwrap_err(), "Enter a pairing code.");
        assert_eq!(
            resolve_pairing_target("ftp://box", "C").unwrap_err(),
            "Backend URL is invalid."
        );
    }

    #[test]
    fn endpoints_and_ids() {
        assert_eq!(
            endpoint_url("https://box.example.com/", "/oauth/token"),
            "https://box.example.com/oauth/token"
        );
        assert_eq!(
            endpoint_url("http://127.0.0.1:3773", "/api/x?y=1"),
            "http://127.0.0.1:3773/api/x?y=1"
        );
        assert_eq!(rpc_socket_base("ws://127.0.0.1:3773/"), "ws://127.0.0.1:3773/ws");
        assert_eq!(rpc_socket_base("wss://box/t3"), "wss://box/t3");
        assert_eq!(
            bearer_connection_id("env", "https://box.example.com/"),
            "bearer:env:https://box.example.com"
        );
    }
}
