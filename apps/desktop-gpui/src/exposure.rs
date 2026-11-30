//! Network access for the bundled server, as the Electron shell decides it
//! (`apps/desktop/src/backend/DesktopServerExposure.ts`, `tailscaleEndpointProvider.ts`,
//! `settings/DesktopAppSettings.ts`): the saved exposure mode and Tailscale Serve choice, the
//! address the server binds, and the endpoints pairing links advertise. Electron relaunches
//! itself when the binding changes; this client restarts only the server it launched.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DEFAULT_TAILSCALE_SERVE_PORT: u16 = 443;
const LOOPBACK_HOST: &str = "127.0.0.1";
const LAN_BIND_HOST: &str = "0.0.0.0";
/// `TAILSCALE_STATUS_CACHE_TTL`: unchanged addresses keep the last status this long.
const TAILSCALE_STATUS_TTL: Duration = Duration::from_secs(60);
const TAILSCALE_STATUS_TIMEOUT: Duration = Duration::from_millis(3_500);
const TAILSCALE_PROBE_TIMEOUT: Duration = Duration::from_millis(2_500);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    LocalOnly,
    NetworkAccessible,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::LocalOnly => "local-only",
            Mode::NetworkAccessible => "network-accessible",
        }
    }
}

/// The parts of `DesktopSettings` this client keeps, beside its preferences: network access and
/// the update track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub server_exposure_mode: Mode,
    pub tailscale_serve_enabled: bool,
    pub tailscale_serve_port: u16,
    /// The update track About saves (`DesktopSettings.updateChannel`); `None` follows the build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_channel: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            server_exposure_mode: Mode::LocalOnly,
            tailscale_serve_enabled: false,
            tailscale_serve_port: DEFAULT_TAILSCALE_SERVE_PORT,
            update_channel: None,
        }
    }
}

fn path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        return Some(PathBuf::from(dir).join("desktop-settings.json"));
    }
    Some(
        dirs::config_dir()?
            .join("t3code-gpui")
            .join("desktop-settings.json"),
    )
}

impl Settings {
    pub fn load() -> Self {
        let mut settings: Settings = path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // `normalizeTailscaleServePort`.
        if settings.tailscale_serve_port == 0 {
            settings.tailscale_serve_port = DEFAULT_TAILSCALE_SERVE_PORT;
        }
        settings
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = path().ok_or_else(|| std::io::Error::other("no settings folder"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self).unwrap_or_default())
    }
}

/// One IPv4 address of a network interface.
#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    pub name: String,
    pub address: Ipv4Addr,
}

/// `isTailscaleIpv4Address`: Tailscale's CGNAT range, 100.64.0.0/10.
pub fn is_tailscale_ipv4(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    first == 100 && (64..=127).contains(&second)
}

/// The machine's non-loopback IPv4 addresses.
#[cfg(unix)]
pub fn interfaces() -> Vec<Interface> {
    let mut found = Vec::new();
    // SAFETY: getifaddrs fills a list this function walks and then frees exactly once.
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return found;
        }
        let mut cursor = head;
        while !cursor.is_null() {
            let entry = &*cursor;
            cursor = entry.ifa_next;
            if entry.ifa_addr.is_null()
                || i32::from((*entry.ifa_addr).sa_family) != libc::AF_INET
                || entry.ifa_flags & libc::IFF_LOOPBACK as u32 != 0
            {
                continue;
            }
            let addr = &*(entry.ifa_addr as *const libc::sockaddr_in);
            let address = Ipv4Addr::from(u32::from_be(addr.sin_addr.s_addr));
            let name = std::ffi::CStr::from_ptr(entry.ifa_name)
                .to_string_lossy()
                .into_owned();
            found.push(Interface { name, address });
        }
        libc::freeifaddrs(head);
    }
    found
}

/// Without `getifaddrs`, the address the default route leaves from (no packet is sent).
#[cfg(not(unix))]
pub fn interfaces() -> Vec<Interface> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0");
    let address = socket
        .ok()
        .and_then(|socket| socket.connect("8.8.8.8:80").ok().map(|_| socket))
        .and_then(|socket| socket.local_addr().ok());
    match address {
        Some(std::net::SocketAddr::V4(address)) if !address.ip().is_loopback() => {
            vec![Interface {
                name: "default".into(),
                address: *address.ip(),
            }]
        }
        _ => Vec::new(),
    }
}

/// Private bridges and VM adapters are fallbacks; host bridges can carry the real LAN address.
fn host_only(name: &str) -> bool {
    const PREFIXES: [&str; 14] = [
        "utun", "ipsec", "ppp", "tun", "tap", "wg", "docker", "br-", "veth", "virbr", "vmnet",
        "vboxnet", "VirtualBox", "VMware",
    ];
    PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || name
            .strip_prefix("bridge")
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// `resolveLanAdvertisedHost`: an override, else the first usable address off a host-only
/// adapter, else any usable one.
pub fn lan_host(interfaces: &[Interface], explicit: Option<&str>) -> Option<String> {
    if let Some(host) = explicit.map(str::trim).filter(|h| !h.is_empty()) {
        return Some(host.to_owned());
    }
    let usable: Vec<&Interface> = interfaces
        .iter()
        .filter(|i| {
            let [a, b, ..] = i.address.octets();
            a != 127 && !(a == 169 && b == 254) && !is_tailscale_ipv4(i.address)
        })
        .collect();
    usable
        .iter()
        .find(|i| !host_only(&i.name))
        .or(usable.first())
        .map(|i| i.address.to_string())
}

fn lan_override() -> Option<String> {
    std::env::var("T3CODE_DESKTOP_LAN_HOST").ok()
}

/// `DesktopServerExposureState`, and the address the server binds for it.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub mode: Mode,
    pub bind_host: &'static str,
    pub endpoint_url: Option<String>,
    pub advertised_host: Option<String>,
    pub tailscale_serve_enabled: bool,
    pub tailscale_serve_port: u16,
}

impl State {
    pub fn to_json(&self) -> Value {
        json!({
            "mode": self.mode.as_str(),
            "endpointUrl": self.endpoint_url,
            "advertisedHost": self.advertised_host,
            "tailscaleServeEnabled": self.tailscale_serve_enabled,
            "tailscaleServePort": self.tailscale_serve_port,
        })
    }
}

/// `resolveRuntimeState`: network access binds every interface, but only while some address
/// (on the LAN, or Tailscale's) can reach it; otherwise the server stays on loopback and the
/// change is refused.
pub fn resolve(settings: &Settings, port: u16, interfaces: &[Interface]) -> (State, bool) {
    let advertised = lan_host(interfaces, lan_override().as_deref());
    let tailscale = interfaces.iter().any(|i| is_tailscale_ipv4(i.address));
    let wants = settings.server_exposure_mode == Mode::NetworkAccessible;
    let unavailable = wants && advertised.is_none() && !tailscale;
    let network = wants && !unavailable;
    let state = State {
        mode: if network {
            Mode::NetworkAccessible
        } else {
            Mode::LocalOnly
        },
        bind_host: if network { LAN_BIND_HOST } else { LOOPBACK_HOST },
        endpoint_url: advertised
            .as_ref()
            .filter(|_| network)
            .map(|host| format!("http://{host}:{port}")),
        advertised_host: advertised.filter(|_| network),
        tailscale_serve_enabled: settings.tailscale_serve_enabled,
        tailscale_serve_port: settings.tailscale_serve_port,
    };
    (state, unavailable)
}

/// `createAdvertisedEndpoint`.
#[allow(clippy::too_many_arguments)]
fn endpoint(
    id: String,
    label: &str,
    provider: (&str, &str, &str, bool),
    http_base: &str,
    reachability: &str,
    status: &str,
    hosted: Option<&str>,
    is_default: bool,
    description: &str,
    source: &str,
) -> Value {
    let base = match url::Url::parse(http_base) {
        Ok(mut url) => {
            url.set_path("/");
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        }
        Err(_) => http_base.to_owned(),
    };
    let ws = base
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    let hosted = hosted.unwrap_or(if base.starts_with("http:") {
        "mixed-content-blocked"
    } else {
        "unknown"
    });
    let (provider_id, provider_label, kind, addon) = provider;
    let mut value = json!({
        "id": id,
        "label": label,
        "provider": {"id": provider_id, "label": provider_label, "kind": kind, "isAddon": addon},
        "httpBaseUrl": base,
        "wsBaseUrl": ws,
        "reachability": reachability,
        "compatibility": {"hostedHttpsApp": hosted, "desktopApp": "compatible"},
        "source": source,
        "status": status,
        "description": description,
    });
    if is_default {
        value["isDefault"] = json!(true);
    }
    value
}

const CORE: (&str, &str, &str, bool) = ("desktop-core", "Desktop", "core", false);
const MANUAL: (&str, &str, &str, bool) = ("manual", "Manual", "manual", false);
const TAILSCALE: (&str, &str, &str, bool) = ("tailscale", "Tailscale", "private-network", true);
const VPN: (&str, &str, &str, bool) = ("vpn", "VPN", "private-network", true);

/// `resolveDesktopCoreAdvertisedEndpoints`: this machine, the LAN, and any HTTPS endpoints set
/// in `T3CODE_DESKTOP_HTTPS_ENDPOINTS`.
fn core_endpoints(state: &State, port: u16) -> Vec<Value> {
    let local = format!("http://{LOOPBACK_HOST}:{port}");
    let mut endpoints = vec![endpoint(
        format!("desktop-loopback:{port}"),
        "This machine",
        CORE,
        &local,
        "loopback",
        "available",
        None,
        false,
        "Loopback endpoint for this desktop app.",
        "desktop-core",
    )];
    if let Some(url) = &state.endpoint_url {
        endpoints.push(endpoint(
            format!("desktop-lan:{url}"),
            "Local network",
            CORE,
            url,
            "lan",
            "available",
            None,
            true,
            "Reachable from devices on the same network.",
            "desktop-core",
        ));
    }
    let custom = std::env::var("T3CODE_DESKTOP_HTTPS_ENDPOINTS").unwrap_or_default();
    for url in custom.split(',').map(str::trim).filter(|u| !u.is_empty()) {
        if url::Url::parse(url).is_err() {
            continue;
        }
        let https = url.starts_with("https://");
        endpoints.push(endpoint(
            format!("manual:{url}"),
            if https { "Custom HTTPS" } else { "Custom endpoint" },
            MANUAL,
            url,
            "public",
            "unknown",
            https.then_some("compatible"),
            false,
            if https {
                "User-configured HTTPS endpoint for this desktop backend."
            } else {
                "User-configured endpoint for this desktop backend."
            },
            "user",
        ));
    }
    endpoints
}

/// What `tailscale status --json` says about this node (`TailscaleStatus`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TailscaleStatus {
    pub running: Option<bool>,
    pub magic_dns_name: Option<String>,
    pub ipv4: Vec<Ipv4Addr>,
}

/// `parseTailscaleStatus`.
pub fn parse_tailscale_status(json: &str) -> Option<TailscaleStatus> {
    let value: Value = serde_json::from_str(json).ok()?;
    let this = value.get("Self");
    Some(TailscaleStatus {
        running: value
            .get("BackendState")
            .map(|state| state.as_str() == Some("Running")),
        magic_dns_name: this
            .and_then(|s| s.get("DNSName"))
            .and_then(Value::as_str)
            .map(|name| name.trim().trim_end_matches('.').to_owned())
            .filter(|name| !name.is_empty()),
        ipv4: this
            .and_then(|s| s.get("TailscaleIPs"))
            .and_then(Value::as_array)
            .map(|ips| {
                ips.iter()
                    .filter_map(Value::as_str)
                    .filter_map(|ip| ip.parse::<Ipv4Addr>().ok())
                    .filter(|ip| is_tailscale_ipv4(*ip))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

static STATUS_CACHE: Mutex<Option<(String, Instant, Option<TailscaleStatus>)>> = Mutex::new(None);

/// `readTailscaleStatus`, cached by the interface addresses so a new network re-reads it.
async fn tailscale_status(interfaces: &[Interface]) -> Option<TailscaleStatus> {
    let mut key: Vec<String> = interfaces
        .iter()
        .filter(|i| is_tailscale_ipv4(i.address))
        .map(|i| i.address.to_string())
        .collect();
    key.sort();
    key.dedup();
    let key = key.join(",");
    if let Ok(cache) = STATUS_CACHE.lock()
        && let Some((cached, at, status)) = cache.as_ref()
        && *cached == key
        && at.elapsed() < TAILSCALE_STATUS_TTL
    {
        return status.clone();
    }
    let executable = if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    let output = tokio::time::timeout(
        TAILSCALE_STATUS_TIMEOUT,
        tokio::process::Command::new(executable)
            .args(["status", "--json"])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let status = match output {
        Ok(Ok(output)) if output.status.success() => {
            parse_tailscale_status(&String::from_utf8_lossy(&output.stdout))
        }
        _ => None,
    };
    if let Ok(mut cache) = STATUS_CACHE.lock() {
        *cache = Some((key, Instant::now(), status.clone()));
    }
    status
}

/// `isTailscaleInterface`: a CGNAT address on an adapter named for Tailscale.
fn tailscale_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .strip_prefix("tailscale")
        .is_some_and(|rest| rest.is_empty() || rest.chars().all(|c| c.is_ascii_digit()) || rest == "ipv4" || rest == "ipv6")
}

/// `resolveTailscaleIpAdvertisedEndpoints`.
fn tailscale_ip_endpoints(
    port: u16,
    interfaces: &[Interface],
    status: Option<&TailscaleStatus>,
) -> Vec<Value> {
    let tailnet: &[Ipv4Addr] = match status {
        Some(status) if status.running != Some(false) => &status.ipv4,
        _ => &[],
    };
    let runs_tailscale = !tailnet.is_empty()
        || interfaces
            .iter()
            .any(|i| tailscale_interface(&i.name) && is_tailscale_ipv4(i.address));
    let mut seen = std::collections::HashSet::new();
    let mut endpoints = Vec::new();
    for interface in interfaces {
        if !is_tailscale_ipv4(interface.address) || !seen.insert(interface.address) {
            continue;
        }
        let tailscale =
            tailscale_interface(&interface.name) || tailnet.contains(&interface.address);
        if !tailscale && runs_tailscale {
            continue;
        }
        let base = format!("http://{}:{port}", interface.address);
        endpoints.push(if tailscale {
            endpoint(
                format!("tailscale-ip:{base}"),
                "Tailscale IP",
                TAILSCALE,
                &base,
                "private-network",
                "available",
                None,
                false,
                "Reachable from devices on the same Tailnet.",
                "desktop-addon",
            )
        } else {
            endpoint(
                format!("vpn-ip:{base}"),
                "VPN IP",
                VPN,
                &base,
                "private-network",
                "available",
                None,
                false,
                "Reachable from devices on the same VPN.",
                "desktop-addon",
            )
        });
    }
    endpoints
}

/// `buildTailscaleHttpsBaseUrl`.
pub fn tailscale_https_base(dns_name: &str, serve_port: u16) -> String {
    if serve_port == DEFAULT_TAILSCALE_SERVE_PORT {
        format!("https://{dns_name}/")
    } else {
        format!("https://{dns_name}:{serve_port}/")
    }
}

/// `probeTailscaleHttpsEndpoint`: the Serve URL answers with this server's own descriptor.
async fn serves_this_backend(http: &reqwest::Client, base: &str, port: u16) -> bool {
    let descriptor = |url: String| {
        let http = http.clone();
        async move {
            let response = http
                .get(url)
                .timeout(TAILSCALE_PROBE_TIMEOUT)
                .send()
                .await
                .ok()?;
            if !response.status().is_success() {
                return None;
            }
            let value: Value = response.json().await.ok()?;
            value
                .get("environmentId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }
    };
    let local = descriptor(format!(
        "http://{LOOPBACK_HOST}:{port}/.well-known/t3/environment"
    ))
    .await;
    let remote = descriptor(format!("{base}.well-known/t3/environment")).await;
    matches!((local, remote), (Some(a), Some(b)) if a == b)
}

/// `getAdvertisedEndpoints`. Tailscale is asked only once network access or Serve is on, as
/// the Mac App Store build can prompt for access otherwise.
pub async fn advertised_endpoints(
    state: &State,
    port: u16,
    interfaces: &[Interface],
    http: &reqwest::Client,
) -> Vec<Value> {
    let mut endpoints = core_endpoints(state, port);
    if state.mode != Mode::NetworkAccessible && !state.tailscale_serve_enabled {
        return endpoints;
    }
    let status = tailscale_status(interfaces).await;
    endpoints.extend(tailscale_ip_endpoints(port, interfaces, status.as_ref()));
    if let Some(dns) = status.as_ref().and_then(|s| s.magic_dns_name.clone()) {
        let base = tailscale_https_base(&dns, state.tailscale_serve_port);
        let reachable =
            state.tailscale_serve_enabled && serves_this_backend(http, &base, port).await;
        endpoints.push(endpoint(
            format!("tailscale-magicdns:{base}"),
            "Tailscale HTTPS",
            TAILSCALE,
            &base,
            "private-network",
            if reachable { "available" } else { "unavailable" },
            Some(if reachable {
                "compatible"
            } else {
                "requires-configuration"
            }),
            false,
            if reachable {
                "HTTPS endpoint served by Tailscale Serve."
            } else {
                "MagicDNS hostname. Configure Tailscale Serve for HTTPS access."
            },
            "desktop-addon",
        ));
    }
    endpoints
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(name: &str, address: &str) -> Interface {
        Interface {
            name: name.into(),
            address: address.parse().unwrap(),
        }
    }

    #[test]
    fn lan_host_prefers_real_adapters_and_skips_tailscale() {
        let interfaces = [
            iface("docker0", "172.17.0.1"),
            iface("tailscale0", "100.101.1.2"),
            iface("wlan0", "192.168.1.20"),
        ];
        assert_eq!(lan_host(&interfaces, None).as_deref(), Some("192.168.1.20"));
        assert_eq!(
            lan_host(&interfaces[..2], None).as_deref(),
            Some("172.17.0.1")
        );
        assert_eq!(
            lan_host(&interfaces, Some(" box.local ")).as_deref(),
            Some("box.local")
        );
        assert_eq!(lan_host(&[iface("tailscale0", "100.64.0.1")], None), None);
    }

    #[test]
    fn network_access_needs_a_reachable_address() {
        let settings = Settings {
            server_exposure_mode: Mode::NetworkAccessible,
            ..Settings::default()
        };
        let (state, unavailable) = resolve(&settings, 3773, &[iface("wlan0", "10.0.0.5")]);
        assert!(!unavailable);
        assert_eq!(state.bind_host, "0.0.0.0");
        assert_eq!(state.endpoint_url.as_deref(), Some("http://10.0.0.5:3773"));
        let (state, unavailable) = resolve(&settings, 3773, &[]);
        assert!(unavailable);
        assert_eq!(state.mode, Mode::LocalOnly);
        assert_eq!(state.bind_host, "127.0.0.1");
        let (state, unavailable) = resolve(&settings, 3773, &[iface("tailscale0", "100.70.0.1")]);
        assert!(!unavailable);
        assert_eq!(state.bind_host, "0.0.0.0");
        assert_eq!(state.endpoint_url, None);
    }

    #[test]
    fn endpoints_match_the_desktop_shell() {
        let (state, _) = resolve(
            &Settings {
                server_exposure_mode: Mode::NetworkAccessible,
                ..Settings::default()
            },
            3773,
            &[iface("wlan0", "10.0.0.5")],
        );
        let endpoints = core_endpoints(&state, 3773);
        assert_eq!(endpoints[0]["id"], "desktop-loopback:3773");
        assert_eq!(endpoints[0]["httpBaseUrl"], "http://127.0.0.1:3773/");
        assert_eq!(endpoints[1]["id"], "desktop-lan:http://10.0.0.5:3773");
        assert_eq!(endpoints[1]["isDefault"], true);
        assert_eq!(endpoints[1]["wsBaseUrl"], "ws://10.0.0.5:3773/");
        assert_eq!(
            endpoints[1]["compatibility"]["hostedHttpsApp"],
            "mixed-content-blocked"
        );
        let status = parse_tailscale_status(
            r#"{"BackendState":"Running","Self":{"DNSName":"box.tail1.ts.net.","TailscaleIPs":["100.70.0.1","fd7a::1"]}}"#,
        )
        .unwrap();
        assert_eq!(status.magic_dns_name.as_deref(), Some("box.tail1.ts.net"));
        let ips = tailscale_ip_endpoints(3773, &[iface("tailscale0", "100.70.0.1")], Some(&status));
        assert_eq!(ips[0]["id"], "tailscale-ip:http://100.70.0.1:3773");
        assert_eq!(tailscale_https_base("box.tail1.ts.net", 443), "https://box.tail1.ts.net/");
        assert_eq!(
            tailscale_https_base("box.tail1.ts.net", 8443),
            "https://box.tail1.ts.net:8443/"
        );
    }
}
