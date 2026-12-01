//! Routes to a saved environment (`connection/routes.ts`) and the host classes they are named by
//! (`packages/shared/src/hostClassification.ts`).

use super::catalog::SavedRoute;

/// `ConnectionRouteKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteKind {
    Relay,
    Loopback,
    Lan,
    Tailnet,
    Vpn,
    Public,
    Ssh,
}

impl RouteKind {
    /// `ROUTE_KIND_RANK`: nearer routes are preferred.
    pub fn rank(self) -> u8 {
        match self {
            RouteKind::Loopback => 0,
            RouteKind::Lan => 1,
            RouteKind::Tailnet | RouteKind::Vpn => 2,
            RouteKind::Public => 3,
            RouteKind::Ssh => 4,
            RouteKind::Relay => 5,
        }
    }

    /// `routeKindLabel` on the map.
    pub fn label(self) -> &'static str {
        match self {
            RouteKind::Relay => "T3 Connect",
            RouteKind::Loopback => "This device",
            RouteKind::Lan => "LAN",
            RouteKind::Tailnet => "Tailscale",
            RouteKind::Vpn => "VPN",
            RouteKind::Public => "Public",
            RouteKind::Ssh => "SSH",
        }
    }
}

pub fn normalize_hostname(host: &str) -> String {
    host.to_lowercase()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_owned()
}

fn ipv4(host: &str) -> Option<[u16; 4]> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut out = [0u16; 4];
    for (slot, part) in out.iter_mut().zip(parts) {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: u16 = part.parse().ok()?;
        if value > 255 {
            return None;
        }
        *slot = value;
    }
    Some(out)
}

fn ipv6(host: &str) -> Option<[u16; 8]> {
    if !host.contains(':') {
        return None;
    }
    let halves: Vec<&str> = host.split("::").collect();
    if halves.len() > 2 {
        return None;
    }
    let split = |s: &str| -> Vec<String> {
        if s.is_empty() {
            Vec::new()
        } else {
            s.split(':').map(str::to_owned).collect()
        }
    };
    let head = split(halves[0]);
    let tail = if halves.len() == 2 { split(halves[1]) } else { Vec::new() };
    let valid = |p: &String| (1..=4).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_hexdigit());
    if !head.iter().chain(tail.iter()).all(valid) {
        return None;
    }
    let missing = 8i32 - head.len() as i32 - tail.len() as i32;
    if (halves.len() == 1 && missing != 0) || (halves.len() == 2 && missing < 1) {
        return None;
    }
    let mut out = [0u16; 8];
    let all: Vec<u16> = head
        .iter()
        .map(|p| u16::from_str_radix(p, 16).unwrap_or(0))
        .chain(std::iter::repeat_n(0, missing.max(0) as usize))
        .chain(tail.iter().map(|p| u16::from_str_radix(p, 16).unwrap_or(0)))
        .collect();
    out.copy_from_slice(&all[..8]);
    Some(out)
}

fn ipv4_mapped(host: &str) -> Option<[u16; 4]> {
    let suffix = host.strip_prefix("::ffff:")?;
    if let Some(dotted) = ipv4(suffix) {
        return Some(dotted);
    }
    let parts: Vec<&str> = suffix.split(':').collect();
    if parts.len() != 2 {
        return None;
    }
    let high = u16::from_str_radix(parts[0], 16).ok()?;
    let low = u16::from_str_radix(parts[1], 16).ok()?;
    Some([high >> 8, high & 0xff, low >> 8, low & 0xff])
}

fn private_ipv4(p: [u16; 4]) -> bool {
    p[0] == 0
        || p[0] == 10
        || p[0] == 127
        || (p[0] == 100 && (64..=127).contains(&p[1]))
        || (p[0] == 172 && (16..=31).contains(&p[1]))
        || (p[0] == 192 && p[1] == 168)
        || (p[0] == 169 && p[1] == 254)
        || (p[0] == 198 && (18..=19).contains(&p[1]))
}

pub fn is_loopback_host(host: &str) -> bool {
    let host = normalize_hostname(host);
    host == "localhost" || host == "::1" || ipv4(&host).is_some_and(|p| p[0] == 127)
}

/// MagicDNS or `fd7a:115c:a1e0::/48`.
pub fn is_tailnet_host(host: &str) -> bool {
    let host = normalize_hostname(host);
    host.ends_with(".ts.net")
        || ipv6(&host).is_some_and(|a| a[0] == 0xfd7a && a[1] == 0x115c && a[2] == 0xa1e0)
}

pub fn is_shared_address_space_host(host: &str) -> bool {
    ipv4(&normalize_hostname(host)).is_some_and(|p| p[0] == 100 && (64..=127).contains(&p[1]))
}

pub fn is_private_network_host(host: &str) -> bool {
    let host = normalize_hostname(host);
    if host == "::"
        || is_loopback_host(&host)
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host == "home.arpa"
        || host.ends_with(".home.arpa")
        || (!host.contains('.') && !host.contains(':'))
        || host.ends_with(".ts.net")
    {
        return true;
    }
    if let Some(parts) = ipv4(&host).or_else(|| ipv4_mapped(&host)) {
        return private_ipv4(parts);
    }
    let first = host.split(':').next().unwrap_or_default();
    if !host.contains(':') || first.is_empty() || first.len() > 4 {
        return false;
    }
    u16::from_str_radix(first, 16)
        .is_ok_and(|hextet| (hextet & 0xfe00) == 0xfc00 || (hextet & 0xffc0) == 0xfe80)
}

fn direct_kind(host: &str, tailscale: bool) -> RouteKind {
    if is_loopback_host(host) {
        RouteKind::Loopback
    } else if tailscale || is_tailnet_host(host) {
        RouteKind::Tailnet
    } else if is_shared_address_space_host(host) {
        RouteKind::Vpn
    } else if is_private_network_host(host) {
        RouteKind::Lan
    } else {
        RouteKind::Public
    }
}

pub fn hostname(http_base_url: &str) -> Option<String> {
    let url = url::Url::parse(http_base_url).ok()?;
    url.host_str().map(normalize_hostname)
}

/// `connectionRouteKind`.
pub fn route_kind(route: &SavedRoute) -> RouteKind {
    match route {
        SavedRoute::Relay => RouteKind::Relay,
        SavedRoute::Ssh { .. } => RouteKind::Ssh,
        SavedRoute::Bearer {
            http_base_url,
            tailscale,
            ..
        } => match hostname(http_base_url) {
            Some(host) => direct_kind(&host, *tailscale),
            None => RouteKind::Public,
        },
    }
}

fn is_https(route: &SavedRoute) -> bool {
    route
        .http_base_url()
        .is_some_and(|url| url.starts_with("https:"))
}

/// `connectionRouteLabel` / `connectionRouteLabelText`.
pub fn route_label(route: &SavedRoute) -> String {
    match route_kind(route) {
        // Tailscale Serve answers over HTTPS on the machine's name; the same machine's plain
        // address is another route, so the two are told apart.
        RouteKind::Tailnet if is_https(route) => "Tailscale HTTPS".into(),
        RouteKind::Public => route
            .http_base_url()
            .and_then(hostname)
            .unwrap_or_else(|| crate::i18n::t("Remote link")),
        RouteKind::Ssh => match route {
            SavedRoute::Ssh { target, .. } => match &target.username {
                Some(user) if !user.is_empty() => format!("SSH {user}@{}", target.hostname),
                _ => format!("SSH {}", target.hostname),
            },
            _ => "SSH".into(),
        },
        kind => kind_text(kind),
    }
}

/// `routeKindLabel` as the map and lists show it: two kinds are words, the rest names.
fn kind_text(kind: RouteKind) -> String {
    match kind {
        RouteKind::Loopback => crate::i18n::t("This device"),
        RouteKind::Public => {
            crate::i18n::t_ctx("Public", "kind of network route: a public internet address")
        }
        kind => kind.label().into(),
    }
}

/// The map's pill: the kind, or the route's own label when it says more (Tailscale HTTPS).
pub fn route_pill_label(route: &SavedRoute) -> String {
    match route_kind(route) {
        RouteKind::Tailnet if is_https(route) => "Tailscale HTTPS".into(),
        kind => kind_text(kind),
    }
}

/// `connectionRouteAddress`: what the routes list shows under a route's name.
pub fn route_address(route: &SavedRoute) -> Option<String> {
    match route {
        SavedRoute::Ssh { target, .. } => Some(target.alias.clone()),
        other => other.http_base_url().map(str::to_owned),
    }
}

/// `routeKeepsItsHost`: TLS proves who answers, and loopback cannot move. Any other plain http
/// address, a tailnet one too once Tailscale is down, can belong to another machine after a
/// network change.
pub fn route_keeps_its_host(route: &SavedRoute) -> bool {
    is_https(route) || route_kind(route) == RouteKind::Loopback
}

/// `isNearbyAddress`: a loopback or LAN host answers within a few seconds or is not there.
pub fn is_nearby_address(http_base_url: &str) -> bool {
    hostname(http_base_url)
        .is_some_and(|host| matches!(direct_kind(&host, false), RouteKind::Loopback | RouteKind::Lan))
}

/// `insertRoute`: before the first route of a farther kind (or of its own kind, for a route
/// paired at a new address so its fresh credential connects first).
pub fn insert_route(routes: &mut Vec<SavedRoute>, route: SavedRoute, ahead_of_same_kind: bool) {
    let kind = route_kind(&route);
    let index = routes.iter().position(|existing| {
        let existing_kind = route_kind(existing);
        existing_kind.rank() > kind.rank() || (ahead_of_same_kind && existing_kind == kind)
    });
    match index {
        Some(index) => routes.insert(index, route),
        None => routes.push(route),
    }
}

/// `upsertRoute`: replaces the route with the same id, else inserts it ahead of its kind.
pub fn upsert_route(routes: &mut Vec<SavedRoute>, route: SavedRoute) {
    match routes.iter().position(|r| r.id() == route.id()) {
        Some(index) => routes[index] = route,
        None => insert_route(routes, route, true),
    }
}

fn trim_slashes(url: &str) -> &str {
    url.trim_end_matches('/')
}

/// `sshTargetKey`.
pub fn ssh_target_key(target: &super::catalog::SshTarget) -> String {
    serde_json::json!([target.alias, target.hostname, target.username, target.port]).to_string()
}

/// `ReportedEndpoint`: an address the server says it answers on (`config.directEndpoints`).
#[derive(Clone, Debug, PartialEq)]
pub struct ReportedEndpoint {
    pub http_base_url: String,
    pub kind: Option<String>,
}

impl ReportedEndpoint {
    pub fn parse_all(value: &serde_json::Value) -> Vec<Self> {
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        Some(Self {
                            http_base_url: item.get("httpBaseUrl")?.as_str()?.to_owned(),
                            kind: item.get("kind").and_then(serde_json::Value::as_str).map(str::to_owned),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// `credentialConnectionId`: the route whose credential a learned route borrows.
pub fn credential_connection_id(connection_id: &str) -> &str {
    match connection_id.find('@') {
        Some(at) if connection_id.starts_with("learned:") => &connection_id[at + 1..],
        _ => connection_id,
    }
}

fn learned_connection_id(environment_id: &str, origin: &str, shared: Option<&str>) -> String {
    match shared {
        None => format!("learned:{environment_id}:{origin}"),
        Some(credential) => format!("learned:{environment_id}:{origin}@{credential}"),
    }
}

/// `tokenAllowsPlainHttp`: a paired token goes to a plain HTTP address outside the tailnet only
/// when it was paired that way.
fn token_allows_plain_http(routes: &[SavedRoute], credential_id: &str) -> bool {
    routes
        .iter()
        .find(|route| route.id() == credential_id)
        .is_some_and(|route| {
            route.http_base_url().is_some_and(|url| url.starts_with("http:"))
                && matches!(route_kind(route), RouteKind::Lan | RouteKind::Public)
        })
}

/// `sendsTokenInClear`: whether connecting over `route` would send a paired token over plain
/// HTTP it wasn't paired over. Checked against the token the route borrows, so a route learned
/// before this rule existed is refused too.
pub fn sends_token_in_clear(routes: &[SavedRoute], route: &SavedRoute, tailscale: Option<bool>) -> bool {
    let SavedRoute::Bearer {
        connection_id,
        http_base_url,
        tailscale: marked,
        t3_connect: false,
        ..
    } = route
    else {
        return false;
    };
    if tailscale.unwrap_or(*marked) || !http_base_url.starts_with("http:") {
        return false;
    }
    let credential = credential_connection_id(connection_id);
    credential != connection_id && !token_allows_plain_http(routes, credential)
}

/// `usableRoutes`: none sends a paired token over plain HTTP it wasn't paired over.
pub fn usable_routes(routes: &[SavedRoute]) -> Vec<SavedRoute> {
    routes
        .iter()
        .filter(|route| !sends_token_in_clear(routes, route, None))
        .cloned()
        .collect()
}

fn with_network(route: &SavedRoute, tailscale: bool) -> SavedRoute {
    let mut route = route.clone();
    if let SavedRoute::Bearer { tailscale: marked, .. } = &mut route {
        *marked = tailscale;
    }
    route
}

/// `mergeLearnedRoutes`: the saved routes with the addresses the server reported learned, and
/// learned ones it no longer reports dropped. `None` when nothing changed.
pub fn merge_learned_routes(
    environment_id: &str,
    saved: &[SavedRoute],
    active: &SavedRoute,
    reported: &[ReportedEndpoint],
    allow_insecure: bool,
) -> Option<Vec<SavedRoute>> {
    let (t3_connect, shared_credential) = match active {
        SavedRoute::Relay => (true, None),
        SavedRoute::Bearer {
            t3_connect: true, ..
        } => (true, None),
        SavedRoute::Bearer { connection_id, .. } => {
            (false, Some(credential_connection_id(connection_id).to_owned()))
        }
        SavedRoute::Ssh { .. } => return None,
    };
    let mut origins: Vec<(String, url::Url)> = Vec::new();
    let mut tailscale_origins: Vec<String> = Vec::new();
    for endpoint in reported {
        let Ok(url) = url::Url::parse(&endpoint.http_base_url) else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https") || (url.scheme() == "http" && !allow_insecure) {
            continue;
        }
        // A loopback address names whichever device opens it, never the server.
        if url.host_str().is_none_or(is_loopback_host) {
            continue;
        }
        let origin = url.origin().ascii_serialization();
        match origins.iter_mut().find(|(known, _)| *known == origin) {
            Some(slot) => slot.1 = url,
            None => origins.push((origin.clone(), url)),
        }
        if endpoint.kind.as_deref() == Some("tailnet") && !tailscale_origins.contains(&origin) {
            tailscale_origins.push(origin);
        }
    }
    let reported_has = |url: &str| origins.iter().any(|(origin, _)| origin == trim_slashes(url));
    let on_tailnet = |url: &str| tailscale_origins.iter().any(|origin| origin == trim_slashes(url));
    let mut known: Vec<String> = saved
        .iter()
        .filter(|route| !route.is_learned())
        .filter_map(|route| route.http_base_url().map(|url| trim_slashes(url).to_owned()))
        .collect();
    let mut next: Vec<SavedRoute> = Vec::new();
    for route in saved {
        let url = route.http_base_url();
        if !route.is_learned() {
            next.push(match url {
                Some(url) if reported_has(url) => with_network(route, on_tailnet(url)),
                _ => route.clone(),
            });
            continue;
        }
        let Some(url) = url else { continue };
        let normalized = trim_slashes(url).to_owned();
        if !reported_has(url) || known.contains(&normalized) {
            continue;
        }
        if sends_token_in_clear(saved, route, Some(on_tailnet(url))) {
            continue;
        }
        known.push(normalized);
        next.push(with_network(route, on_tailnet(url)));
    }
    for (origin, url) in &origins {
        if known.contains(origin) {
            continue;
        }
        let tailscale = tailscale_origins.contains(origin);
        if url.scheme() == "http"
            && let Some(credential) = &shared_credential
            && !tailscale
            && !token_allows_plain_http(saved, credential)
        {
            continue;
        }
        let host = origin.split_once("://").map_or(origin.as_str(), |(_, host)| host);
        let connection_id = learned_connection_id(environment_id, origin, shared_credential.as_deref());
        let route = SavedRoute::Bearer {
            connection_id,
            http_base_url: format!("{origin}/"),
            ws_base_url: format!("{}://{host}/", if url.scheme() == "https" { "wss" } else { "ws" }),
            token: String::new(),
            tailscale,
            learned: true,
            t3_connect,
            dpop: None,
        };
        insert_route(&mut next, route, false);
    }
    let signature = |routes: &[SavedRoute]| -> Vec<(String, Option<String>, RouteKind)> {
        routes
            .iter()
            .map(|route| (route.id().to_owned(), route.http_base_url().map(str::to_owned), route_kind(route)))
            .collect()
    };
    (signature(saved) != signature(&next)).then_some(next)
}

/// `routesAfterRemoving`: a learned route borrows the credential of the route it was learned
/// over, so it goes with that route.
pub fn routes_after_removing(routes: &[SavedRoute], removed_id: &str) -> Vec<SavedRoute> {
    let Some(removed) = routes.iter().find(|route| route.id() == removed_id) else {
        return routes.to_vec();
    };
    let removed_relay = matches!(removed, SavedRoute::Relay);
    routes
        .iter()
        .filter(|route| {
            if route.id() == removed_id {
                return false;
            }
            if !route.is_learned() {
                return true;
            }
            if route.is_relay_learned() {
                return !removed_relay;
            }
            credential_connection_id(route.id()) != removed_id
        })
        .cloned()
        .collect()
}

/// `canRemoveRoute`: offered only when removing it leaves a route behind. A learned route would
/// be learned again.
pub fn can_remove_route(routes: &[SavedRoute], route: &SavedRoute) -> bool {
    !route.is_learned() && !routes_after_removing(routes, route.id()).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENV: &str = "environment-1";

    fn direct(id: &str, url: &str) -> SavedRoute {
        SavedRoute::bearer(id.into(), url.into(), url.replacen("http", "ws", 1), "t".into())
    }

    fn learned(id: &str, url: &str) -> SavedRoute {
        let mut route = direct(id, url);
        if let SavedRoute::Bearer { learned, token, .. } = &mut route {
            *learned = true;
            token.clear();
        }
        route
    }

    fn lan() -> SavedRoute {
        direct("lan", "http://192.168.1.10:3773/")
    }
    fn tailnet() -> SavedRoute {
        direct("tailnet", "https://desk.tail1234.ts.net/")
    }
    fn public() -> SavedRoute {
        direct("public", "https://desk.example.com/")
    }

    fn reported(urls: &[(&str, Option<&str>)]) -> Vec<ReportedEndpoint> {
        urls.iter()
            .map(|(url, kind)| ReportedEndpoint {
                http_base_url: (*url).into(),
                kind: kind.map(str::to_owned),
            })
            .collect()
    }

    fn merge(saved: &[SavedRoute], active: &SavedRoute, urls: &[(&str, Option<&str>)]) -> Option<Vec<SavedRoute>> {
        merge_learned_routes(ENV, saved, active, &reported(urls), true)
    }

    fn ids(routes: &[SavedRoute]) -> Vec<String> {
        routes.iter().map(|r| r.id().to_owned()).collect()
    }

    fn t3_connect(route: &SavedRoute) -> bool {
        matches!(route, SavedRoute::Bearer { t3_connect: true, .. })
    }

    #[test]
    fn classifies_hosts_like_the_shared_helpers() {
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("127.0.0.2"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_tailnet_host("box.tail1234.ts.net"));
        assert!(is_tailnet_host("fd7a:115c:a1e0::1"));
        assert!(is_shared_address_space_host("100.100.1.2"));
        assert!(is_private_network_host("192.168.1.4"));
        assert!(is_private_network_host("devbox"));
        assert!(is_private_network_host("fe80::1"));
        assert!(!is_private_network_host("example.com"));
        assert!(!is_private_network_host("8.8.8.8"));
    }

    #[test]
    fn classifies_direct_routes_by_address() {
        assert_eq!(route_kind(&lan()), RouteKind::Lan);
        // Tailscale, Cloudflare WARP and Mesh, and other VPNs share 100.64.0.0/10.
        assert_eq!(route_kind(&direct("ip", "http://100.101.102.103:3773/")), RouteKind::Vpn);
        assert_eq!(route_label(&direct("mesh", "http://100.96.0.1:3773/")), "VPN");
        assert_eq!(route_kind(&tailnet()), RouteKind::Tailnet);
        assert_eq!(route_kind(&public()), RouteKind::Public);
        assert_eq!(route_kind(&direct("lo", "http://127.0.0.1:3773/")), RouteKind::Loopback);
        assert_eq!(route_kind(&direct("ts6", "http://[fd7a:115c:a1e0::1]:3773/")), RouteKind::Tailnet);
        assert_eq!(route_label(&direct("ts-ip", "http://[fd7a:115c:a1e0::1]:3773/")), "Tailscale");
        assert_eq!(route_label(&direct("ts-serve", "https://box.tail1234.ts.net/")), "Tailscale HTTPS");
        assert_eq!(route_label(&SavedRoute::Relay), "T3 Connect");
        assert_eq!(route_label(&public()), "desk.example.com");
        assert_eq!(route_pill_label(&public()), "Public");
        let ssh = SavedRoute::Ssh {
            connection_id: "ssh:a".into(),
            target: super::super::catalog::SshTarget {
                alias: "devbox".into(),
                hostname: "devbox.lan".into(),
                username: Some("julius".into()),
                port: None,
            },
            token: String::new(),
        };
        assert_eq!(route_label(&ssh), "SSH julius@devbox.lan");
        assert_eq!(route_address(&ssh).as_deref(), Some("devbox"));
        assert_eq!(route_kind(&ssh).rank(), 4);
    }

    #[test]
    fn knows_which_addresses_reach_the_same_machine_on_every_network() {
        let mut marked = direct("ts-ip", "http://100.101.102.103:3773/");
        if let SavedRoute::Bearer { tailscale, .. } = &mut marked {
            *tailscale = true;
        }
        assert!(route_keeps_its_host(&public()));
        assert!(route_keeps_its_host(&direct("ts-tls", "https://desk.tail1234.ts.net/")));
        assert!(route_keeps_its_host(&direct("lo", "http://127.0.0.1:3773/")));
        assert!(!route_keeps_its_host(&direct("ts", "http://desk.tail1234.ts.net:3773/")));
        assert!(!route_keeps_its_host(&marked));
        assert!(!route_keeps_its_host(&direct("ts-ip", "http://100.101.102.103:3773/")));
        assert!(!route_keeps_its_host(&lan()));
        assert!(!route_keeps_its_host(&direct("http", "http://desk.example.com/")));
        assert!(!route_keeps_its_host(&SavedRoute::Relay));
    }

    #[test]
    fn treats_only_loopback_and_lan_addresses_as_nearby() {
        assert!(is_nearby_address("http://127.0.0.1:3773/"));
        assert!(is_nearby_address("http://192.168.1.10:3773/"));
        assert!(!is_nearby_address("http://100.101.102.103:3773/"));
        assert!(!is_nearby_address("https://desk.tail1234.ts.net/"));
        assert!(!is_nearby_address("https://desk.example.com/"));
        assert!(!is_nearby_address("not a url"));
    }

    #[test]
    fn places_a_new_route_after_faster_kinds_and_ahead_of_t3_connect() {
        let mut routes = vec![SavedRoute::Relay];
        insert_route(&mut routes, lan(), false);
        assert_eq!(routes, vec![lan(), SavedRoute::Relay]);
        insert_route(&mut routes, tailnet(), false);
        assert_eq!(routes, vec![lan(), tailnet(), SavedRoute::Relay]);
        let mut routes = vec![tailnet()];
        insert_route(&mut routes, lan(), false);
        assert_eq!(routes, vec![lan(), tailnet()]);
        let mut routes = vec![lan(), tailnet()];
        insert_route(&mut routes, SavedRoute::Relay, false);
        assert_eq!(routes, vec![lan(), tailnet(), SavedRoute::Relay]);
    }

    #[test]
    fn upserts_keep_the_users_order_and_put_new_pairings_first_of_their_kind() {
        let repaired = direct("lan", "http://192.168.1.11:3773/");
        let mut routes = vec![SavedRoute::Relay, lan()];
        upsert_route(&mut routes, repaired.clone());
        assert_eq!(routes, vec![SavedRoute::Relay, repaired]);
        let pasted = direct("lan-2", "http://192.168.1.11:3773/");
        let mut routes = vec![lan(), tailnet()];
        upsert_route(&mut routes, pasted.clone());
        assert_eq!(routes, vec![pasted, lan(), tailnet()]);
        let vpn = direct("vpn", "http://100.101.102.103:3773/");
        let pasted = direct("ts-2", "http://[fd7a:115c:a1e0::2]:3773/");
        let mut routes = vec![vpn.clone(), tailnet()];
        upsert_route(&mut routes, pasted.clone());
        assert_eq!(routes, vec![vpn, pasted, tailnet()]);
    }

    #[test]
    fn learns_a_lan_address_over_t3_connect_ahead_of_it() {
        let routes = merge(&[SavedRoute::Relay], &SavedRoute::Relay, &[("http://192.168.1.10:3773/", None)]).unwrap();
        assert_eq!(ids(&routes), vec![format!("learned:{ENV}:http://192.168.1.10:3773"), "relay".into()]);
        match &routes[0] {
            SavedRoute::Bearer {
                learned,
                t3_connect,
                ws_base_url,
                ..
            } => {
                assert!(*learned && *t3_connect);
                assert_eq!(ws_base_url, "ws://192.168.1.10:3773/");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn replaces_a_learned_lan_address_when_the_server_reports_a_new_one() {
        let first = merge(&[SavedRoute::Relay], &SavedRoute::Relay, &[("http://192.168.1.10:3773/", None)]).unwrap();
        let moved = merge(&first, &SavedRoute::Relay, &[("http://10.0.0.42:3773/", None)]).unwrap();
        assert_eq!(ids(&moved), vec![format!("learned:{ENV}:http://10.0.0.42:3773"), "relay".into()]);
    }

    #[test]
    fn keeps_a_learned_route_where_the_user_moved_it() {
        let lan_url = ("http://192.168.1.10:3773/", None);
        let first = merge(&[SavedRoute::Relay], &SavedRoute::Relay, &[lan_url]).unwrap();
        let reordered = vec![first[1].clone(), first[0].clone()];
        assert!(merge(&reordered, &SavedRoute::Relay, &[lan_url]).is_none());
        let next = merge(&reordered, &SavedRoute::Relay, &[lan_url, ("http://100.101.102.103:3773/", None)]).unwrap();
        assert_eq!(
            ids(&next),
            vec![
                format!("learned:{ENV}:http://100.101.102.103:3773"),
                "relay".into(),
                format!("learned:{ENV}:http://192.168.1.10:3773"),
            ]
        );
    }

    #[test]
    fn labels_a_learned_address_tailscale_only_while_reported_as_tailnet() {
        let tailscale = ("http://100.101.102.103:3773/", Some("tailnet"));
        let mesh = ("http://100.96.0.1:3773/", Some("lan"));
        let first = merge(&[SavedRoute::Relay], &SavedRoute::Relay, &[tailscale, mesh]).unwrap();
        let labels = |routes: &[SavedRoute]| routes.iter().map(route_label).collect::<Vec<_>>();
        assert_eq!(labels(&first), vec!["Tailscale", "VPN", "T3 Connect"]);
        let corrected = merge(&first, &SavedRoute::Relay, &[(tailscale.0, Some("lan")), mesh]).unwrap();
        assert_eq!(ids(&corrected), ids(&first));
        assert_eq!(labels(&corrected), vec!["VPN", "VPN", "T3 Connect"]);
        assert!(merge(&corrected, &SavedRoute::Relay, &[(tailscale.0, Some("lan")), mesh]).is_none());
    }

    #[test]
    fn leaves_user_routes_alone_and_does_not_learn_a_saved_address() {
        let saved = vec![lan(), SavedRoute::Relay];
        assert!(merge(&saved, &SavedRoute::Relay, &[("http://192.168.1.10:3773", None)]).is_none());
        assert!(merge(&saved, &SavedRoute::Relay, &[]).is_none());
    }

    #[test]
    fn borrows_the_paired_token_when_learned_over_a_bearer_route() {
        let routes = merge(&[lan()], &lan(), &[("https://desk.tail1234.ts.net/", None)]).unwrap();
        let learned = routes.iter().find(|r| route_kind(r) == RouteKind::Tailnet).unwrap();
        assert!(!t3_connect(learned));
        assert_eq!(credential_connection_id(learned.id()), "lan");
    }

    #[test]
    fn keeps_a_token_paired_over_https_off_plain_http_outside_the_tailnet() {
        let saved = vec![public(), SavedRoute::Relay];
        let routes = merge(
            &saved,
            &public(),
            &[
                ("http://192.168.1.10:3773/", Some("lan")),
                ("http://100.101.102.103:3773/", Some("tailnet")),
                ("https://desk.tail1234.ts.net/", Some("tailnet")),
            ],
        )
        .unwrap();
        assert_eq!(
            ids(&routes),
            vec![
                format!("learned:{ENV}:http://100.101.102.103:3773@public"),
                format!("learned:{ENV}:https://desk.tail1234.ts.net@public"),
                "public".into(),
                "relay".into(),
            ]
        );
    }

    #[test]
    fn drops_a_stale_plain_http_route_borrowing_an_https_token() {
        let origin = "http://10.0.0.42:3773";
        let stale = learned(&format!("learned:{ENV}:{origin}@public"), &format!("{origin}/"));
        let saved = vec![stale.clone(), public(), SavedRoute::Relay];
        assert!(sends_token_in_clear(&saved, &stale, None));
        assert_eq!(ids(&usable_routes(&saved)), vec!["public", "relay"]);
        let routes = merge(&saved, &SavedRoute::Relay, &[(&format!("{origin}/"), Some("lan"))]).unwrap();
        assert_eq!(ids(&routes), vec![format!("learned:{ENV}:{origin}"), "public".into(), "relay".into()]);
        assert!(t3_connect(&routes[0]));
    }

    #[test]
    fn keeps_plain_http_routes_that_dont_borrow_the_https_token() {
        let origin = "http://10.0.0.42:3773";
        let over_lan = learned(&format!("learned:{ENV}:{origin}@lan"), &format!("{origin}/"));
        let saved = vec![over_lan, lan(), public(), SavedRoute::Relay];
        assert!(merge(&saved, &public(), &[(&format!("{origin}/"), Some("lan"))]).is_none());
    }

    #[test]
    fn learns_plain_http_lan_addresses_over_a_plain_http_token() {
        let saved = vec![lan(), SavedRoute::Relay];
        let routes = merge(&saved, &lan(), &[("http://10.0.0.42:3773/", Some("lan"))]).unwrap();
        assert_eq!(
            ids(&routes),
            vec!["lan".into(), format!("learned:{ENV}:http://10.0.0.42:3773@lan"), "relay".into()]
        );
    }

    #[test]
    fn skips_plain_http_when_insecure_is_off_and_never_learns_loopback() {
        let reported = reported(&[("http://192.168.1.10:3773/", None), ("http://127.0.0.1:3773/", None)]);
        assert!(merge_learned_routes(ENV, &[SavedRoute::Relay], &SavedRoute::Relay, &reported, false).is_none());
        assert!(merge(&[SavedRoute::Relay], &SavedRoute::Relay, &[("http://127.0.0.1:3773/", None)]).is_none());
    }

    #[test]
    fn removes_learned_routes_with_the_route_whose_credential_they_borrow() {
        let over_relay = merge(&[SavedRoute::Relay], &SavedRoute::Relay, &[("http://192.168.1.10:3773/", None)]).unwrap();
        assert!(routes_after_removing(&over_relay, "relay").is_empty());
        let over_lan = merge(&[lan(), SavedRoute::Relay], &lan(), &[("https://desk.tail1234.ts.net/", None)]).unwrap();
        assert_eq!(ids(&routes_after_removing(&over_lan, "lan")), vec!["relay"]);
        assert_eq!(routes_after_removing(&over_lan, "relay").len(), 2);
        assert!(!can_remove_route(&over_relay, &over_relay[0]));
        assert!(!can_remove_route(&over_relay, &SavedRoute::Relay));
        assert!(can_remove_route(&over_lan, &SavedRoute::Relay));
    }

    #[test]
    fn keeps_the_t3_connect_credential_when_learning_over_a_learned_t3_connect_route() {
        let first = merge(&[SavedRoute::Relay], &SavedRoute::Relay, &[("http://192.168.1.10:3773/", None)]).unwrap();
        let next = merge(
            &first,
            &first[0],
            &[("http://192.168.1.10:3773/", None), ("https://desk.tail1234.ts.net/", None)],
        )
        .unwrap();
        for route in next.iter().filter(|r| route_kind(r) != RouteKind::Relay) {
            assert!(t3_connect(route));
            assert!(!route.id().contains('@'));
        }
    }

    #[test]
    fn saves_a_scheme_change_on_the_same_host_as_a_new_address() {
        let first = merge(&[SavedRoute::Relay], &SavedRoute::Relay, &[("http://desk.local:3773/", None)]).unwrap();
        let moved = merge(&first, &SavedRoute::Relay, &[("https://desk.local:3773/", None)]).unwrap();
        assert_eq!(moved[0].http_base_url(), Some("https://desk.local:3773/"));
    }
}
