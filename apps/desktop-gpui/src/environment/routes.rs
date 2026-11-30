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
}

impl RouteKind {
    /// `ROUTE_KIND_RANK`: nearer routes are preferred.
    pub fn rank(self) -> u8 {
        match self {
            RouteKind::Loopback => 0,
            RouteKind::Lan => 1,
            RouteKind::Tailnet | RouteKind::Vpn => 2,
            RouteKind::Public => 3,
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

/// `connectionRouteLabelText`.
pub fn route_label(route: &SavedRoute) -> String {
    match route_kind(route) {
        RouteKind::Tailnet
            if route
                .http_base_url()
                .is_some_and(|url| url.starts_with("https:")) =>
        {
            "Tailscale HTTPS".into()
        }
        RouteKind::Public => route
            .http_base_url()
            .and_then(hostname)
            .unwrap_or_else(|| "Remote link".into()),
        kind => kind.label().into(),
    }
}

/// The map's pill: the kind, or the route's own label when it says more (Tailscale HTTPS).
pub fn route_pill_label(route: &SavedRoute) -> String {
    match route_kind(route) {
        RouteKind::Tailnet
            if route
                .http_base_url()
                .is_some_and(|url| url.starts_with("https:")) =>
        {
            "Tailscale HTTPS".into()
        }
        kind => kind.label().into(),
    }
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

/// `canRemoveRoute`: a saved environment keeps at least one route.
pub fn can_remove_route(routes: &[SavedRoute]) -> bool {
    routes.len() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bearer(url: &str) -> SavedRoute {
        SavedRoute::Bearer {
            connection_id: format!("bearer:e:{url}"),
            http_base_url: url.into(),
            ws_base_url: url.replace("http", "ws"),
            token: "t".into(),
            tailscale: false,
        }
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
    fn kinds_and_labels() {
        assert_eq!(route_kind(&bearer("http://127.0.0.1:3773/")), RouteKind::Loopback);
        assert_eq!(route_kind(&bearer("http://192.168.0.2:3773/")), RouteKind::Lan);
        assert_eq!(route_kind(&bearer("http://100.80.1.1:3773/")), RouteKind::Vpn);
        assert_eq!(route_label(&bearer("https://box.x.ts.net/")), "Tailscale HTTPS");
        assert_eq!(route_label(&bearer("https://t3.example.com/")), "t3.example.com");
        assert_eq!(route_pill_label(&bearer("https://t3.example.com/")), "Public");
        assert_eq!(route_label(&SavedRoute::Relay), "T3 Connect");
    }

    #[test]
    fn routes_are_kept_nearest_first() {
        let mut routes = vec![bearer("https://t3.example.com/"), SavedRoute::Relay];
        insert_route(&mut routes, bearer("http://192.168.0.2/"), false);
        assert_eq!(route_kind(&routes[0]), RouteKind::Lan);
        upsert_route(&mut routes, bearer("http://localhost:1/"));
        assert_eq!(route_kind(&routes[0]), RouteKind::Loopback);
        assert_eq!(route_kind(routes.last().unwrap()), RouteKind::Relay);
        assert!(can_remove_route(&routes));
        assert!(!can_remove_route(&routes[..1]));
    }
}
