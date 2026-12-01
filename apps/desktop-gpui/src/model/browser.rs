//! The Browser surface's data: address bar input (`packages/shared/src/preview.ts`), the server's
//! preview sessions (`PreviewSessionSnapshot`, `PreviewEvent`), tab titles, zoom steps, browser
//! profiles, recent URLs (`browserHistoryStore.ts`) and the local servers list
//! (`useDiscoveredLocalServers.ts`).

pub mod annotation;
pub mod mini_player;
pub mod viewport;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// `PREVIEW_ZOOM_LEVELS`.
pub const ZOOM_LEVELS: [f64; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

/// The next zoom level up (`1`) or down (`-1`), or back to 100% (`0`), from the nearest level.
pub fn step_zoom(current: f64, direction: i32) -> f64 {
    if direction == 0 {
        return 1.0;
    }
    let index = nearest_zoom_index(current) as i32 + direction.signum();
    ZOOM_LEVELS[index.clamp(0, ZOOM_LEVELS.len() as i32 - 1) as usize]
}

/// `snapZoomFactor`.
pub fn snap_zoom(factor: f64) -> f64 {
    ZOOM_LEVELS[nearest_zoom_index(factor)]
}

fn nearest_zoom_index(factor: f64) -> usize {
    ZOOM_LEVELS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - factor).abs().total_cmp(&(*b - factor).abs()))
        .map_or(7, |(index, _)| index)
}

pub fn zoom_label(factor: f64) -> String {
    format!("{}%", (factor * 100.).round() as i64)
}

/// Why typed input is not a page to open (`PreviewUrlNormalizationError`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlError;

const NON_WEB_SCHEMES: [&str; 15] = [
    "about:",
    "blob:",
    "chrome:",
    "data:",
    "file:",
    "ftp:",
    "javascript:",
    "mailto:",
    "sms:",
    "ssh:",
    "tel:",
    "view-source:",
    "ws:",
    "wss:",
    "devtools:",
];

/// `previewUrlProtocol`: the scheme an input names, lowercased, with its colon.
fn explicit_protocol(input: &str) -> Option<String> {
    let colon = input.find(':')?;
    let scheme = &input[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    (first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
    .then(|| format!("{}:", scheme.to_ascii_lowercase()))
}

/// `URL_SCHEME_WITH_AUTHORITY_PATTERN`: `scheme://`.
fn has_scheme_with_authority(input: &str) -> bool {
    explicit_protocol(input).is_some_and(|p| input[p.len()..].starts_with("//"))
}

/// `LOOPBACK_PREFIX_PATTERN`.
fn loopback_prefix(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    ["localhost", "127.0.0.1", "0.0.0.0", "[::1]", "[::]"]
        .iter()
        .any(|prefix| {
            lower.strip_prefix(prefix).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(':') || rest.starts_with('/')
            })
        })
}

/// `normalizeHostname`.
fn normalize_hostname(host: &str) -> String {
    host.to_ascii_lowercase()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_owned()
}

/// `isLocalLoopbackHost`.
pub fn is_local_loopback_host(host: &str) -> bool {
    let host = normalize_hostname(host);
    if host == "localhost" || host == "::1" {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| p.parse::<u8>().is_ok())
        && parts[0].parse::<u8>() == Ok(127)
}

/// `isLoopbackHost`: the hosts a local server listens on.
pub fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "::1" | "[::1]")
}

/// `normalizePreviewUrl`: an http(s) URL for typed input; loopback hosts default to http.
pub fn normalize_url(raw: &str) -> Result<String, UrlError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(UrlError);
    }
    if explicit_protocol(trimmed).is_some_and(|p| NON_WEB_SCHEMES.contains(&p.as_str())) {
        return Err(UrlError);
    }
    let use_http = loopback_prefix(trimmed);
    let explicit = has_scheme_with_authority(trimmed);
    let candidate = if explicit {
        trimmed.to_owned()
    } else {
        format!("{}://{trimmed}", if use_http { "http" } else { "https" })
    };
    let parsed = url::Url::parse(&candidate).map_err(|_| UrlError)?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(UrlError);
    }
    let host = parsed.host_str().unwrap_or_default();
    let loopback =
        is_local_loopback_host(host) || normalize_hostname(host).ends_with(".localhost");
    if !explicit && !use_http && loopback {
        return url::Url::parse(&format!("http://{trimmed}"))
            .map(|url| url.to_string())
            .map_err(|_| UrlError);
    }
    Ok(parsed.to_string())
}

/// `BROWSER_SEARCH_URL_TEMPLATES` by `browserSearchEngine`, and `resolveSearchUrlTemplate`.
pub fn search_template(engine: &str, custom: &str) -> String {
    let template = match engine {
        "google" => "https://www.google.com/search?q=%s",
        "bing" => "https://www.bing.com/search?q=%s",
        "brave" => "https://search.brave.com/search?q=%s",
        "kagi" => "https://kagi.com/search?q=%s",
        "ecosia" => "https://www.ecosia.org/search?q=%s",
        "custom" if valid_search_template(custom.trim()) => return custom.trim().to_owned(),
        _ => "https://duckduckgo.com/?q=%s",
    };
    template.to_owned()
}

fn fill_template(template: &str, query: &str) -> String {
    template.replace("%s", &encode_component(query))
}

/// `encodeURIComponent`.
fn encode_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `isValidSearchUrlTemplate`.
fn valid_search_template(template: &str) -> bool {
    if !template.contains("%s") {
        return false;
    }
    let authority = |query: &str| {
        let url = url::Url::parse(&fill_template(template, query)).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| {
            format!(
                "{}:{}@{}",
                url.username(),
                url.password().unwrap_or_default(),
                url.host_str().unwrap_or_default()
            )
        })
    };
    matches!((authority("a"), authority("b")), (Some(a), Some(b)) if a == b)
}

/// `resolveAddressBarInput`: a URL for something that looks like one, else a search.
pub fn resolve_address_bar_input(raw: &str, search: &str) -> Result<String, UrlError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || has_scheme_with_authority(trimmed) {
        return normalize_url(trimmed);
    }
    if !trimmed.chars().any(char::is_whitespace) {
        if let Some(protocol) = explicit_protocol(trimmed)
            && (NON_WEB_SCHEMES.contains(&protocol.as_str()) || !bare_host_port(trimmed))
        {
            if protocol != "http:" && protocol != "https:" {
                return Err(UrlError);
            }
            return normalize_url(trimmed);
        }
        let authority = trimmed.split(['/', '?', '#']).next().unwrap_or_default();
        let without_user = authority.rsplit_once('@').map_or(authority, |(_, rest)| rest);
        let host = strip_port(without_user);
        let has_port = host.len() < without_user.len();
        if (has_port || address_host(host) || dotted(host))
            && let Ok(url) = normalize_url(trimmed)
        {
            return Ok(url);
        }
    }
    Ok(fill_template(search, trimmed))
}

/// `BARE_HOST_PORT_PATTERN`: `host:1234` with nothing but a path after.
fn bare_host_port(input: &str) -> bool {
    let Some(colon) = input.find(':') else {
        return false;
    };
    let host = &input[..colon];
    if host.is_empty() || host.contains(['/', '?', '#', '@']) {
        return false;
    }
    let rest = &input[colon + 1..];
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    digits > 0
        && rest[digits..]
            .chars()
            .next()
            .is_none_or(|c| matches!(c, '/' | '?' | '#'))
}

fn strip_port(host: &str) -> &str {
    match host.rfind(':') {
        Some(colon)
            if colon + 1 < host.len() && host[colon + 1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            &host[..colon]
        }
        _ => host,
    }
}

/// `ADDRESS_HOST_PATTERN`: localhost, IPv4, or a bracketed IPv6 address.
fn address_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if host.starts_with('[') && host.ends_with(']') && host.len() > 2 {
        return host[1..host.len() - 1]
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
    }
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| (1..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()))
}

/// `/^[^.]+(?:\.[^.]+)+\.?$/`.
fn dotted(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() >= 2 && parts.iter().all(|p| !p.is_empty())
}

/// `PreviewNavStatus`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "_tag")]
pub enum NavStatus {
    #[default]
    Idle,
    Loading {
        url: String,
        #[serde(default)]
        title: String,
    },
    Success {
        url: String,
        #[serde(default)]
        title: String,
    },
    LoadFailed {
        url: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        code: i64,
        #[serde(default)]
        description: String,
    },
}

impl NavStatus {
    pub fn url(&self) -> Option<&str> {
        match self {
            NavStatus::Idle => None,
            NavStatus::Loading { url, .. }
            | NavStatus::Success { url, .. }
            | NavStatus::LoadFailed { url, .. } => Some(url),
        }
    }

    pub fn title(&self) -> &str {
        match self {
            NavStatus::Idle => "",
            NavStatus::Loading { title, .. }
            | NavStatus::Success { title, .. }
            | NavStatus::LoadFailed { title, .. } => title,
        }
    }
}

/// `PreviewSessionSnapshot`, as far as this client reads it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub thread_id: String,
    pub tab_id: String,
    #[serde(default)]
    pub nav_status: NavStatus,
    #[serde(default)]
    pub can_go_back: bool,
    #[serde(default)]
    pub can_go_forward: bool,
    #[serde(default)]
    pub zoom_factor: Option<f64>,
    #[serde(default)]
    pub viewport: viewport::Viewport,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub runtime: Option<String>,
}

impl Snapshot {
    /// `runtime === "server"`: the server's browser runs it, and only streams it.
    pub fn server_runtime(&self) -> bool {
        self.runtime.as_deref() == Some("server")
    }
}

/// A thread's sessions as the server last said (`ThreadPreviewState`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadSessions {
    pub sessions: BTreeMap<String, Snapshot>,
    pub epoch: Option<String>,
    pub revision: u64,
    pub loaded: bool,
}

/// What a `PreviewEvent` did to a thread's sessions.
#[derive(Clone, Debug, PartialEq)]
pub enum Applied {
    Ignored,
    Changed,
    Closed(String),
    /// The server restarted; its sessions must be listed again.
    Relist,
}

impl ThreadSessions {
    /// `reconcilePreviewServerSessions` for a `PreviewListResult`.
    pub fn reconcile(&mut self, list: &Value) {
        self.sessions = list
            .get("sessions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|s| serde_json::from_value::<Snapshot>(s.clone()).ok())
            .map(|s| (s.tab_id.clone(), s))
            .collect();
        self.epoch = list
            .get("serverEpoch")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.revision = list.get("revision").and_then(Value::as_u64).unwrap_or(0);
        self.loaded = true;
    }

    /// `applyPreviewServerEvent`: events older than the list, or from another server, don't apply.
    pub fn apply(&mut self, event: &Value) -> Applied {
        let epoch = event.get("serverEpoch").and_then(Value::as_str);
        if let (Some(current), Some(epoch)) = (self.epoch.as_deref(), epoch)
            && current != epoch
        {
            return Applied::Relist;
        }
        let revision = event.get("revision").and_then(Value::as_u64).unwrap_or(0);
        if self.loaded && revision <= self.revision {
            return Applied::Ignored;
        }
        self.revision = self.revision.max(revision);
        let Some(tab_id) = event.get("tabId").and_then(Value::as_str) else {
            return Applied::Ignored;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("closed") => {
                self.sessions.remove(tab_id);
                Applied::Closed(tab_id.to_owned())
            }
            Some("failed") => {
                if let Some(session) = self.sessions.get_mut(tab_id) {
                    let text = |key: &str| {
                        event
                            .get(key)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned()
                    };
                    session.nav_status = NavStatus::LoadFailed {
                        url: text("url"),
                        title: text("title"),
                        code: event.get("code").and_then(Value::as_i64).unwrap_or(-2),
                        description: text("description"),
                    };
                }
                Applied::Changed
            }
            Some(_) => match event
                .get("snapshot")
                .and_then(|s| serde_json::from_value::<Snapshot>(s.clone()).ok())
            {
                Some(snapshot) => {
                    self.sessions.insert(tab_id.to_owned(), snapshot);
                    Applied::Changed
                }
                None => Applied::Ignored,
            },
            None => Applied::Ignored,
        }
    }
}

/// `surfaceTitle` for a preview tab: the page's title, else its host, else "Browser".
pub fn tab_title(status: &NavStatus) -> String {
    let Some(url) = status.url() else {
        return crate::i18n::t("Browser");
    };
    let title = status.title().trim();
    if !title.is_empty() {
        return status.title().to_owned();
    }
    url::Url::parse(url)
        .ok()
        .and_then(|url| host_with_port(&url))
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| crate::i18n::t("Browser"))
}

/// `URL.host`: the host and any non-default port.
pub fn host_with_port(url: &url::Url) -> Option<String> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// `describePreviewError`.
pub fn describe_error(description: &str) -> String {
    let friendly = match description {
        "ERR_NAME_NOT_RESOLVED" | "ERR_NAME_RESOLUTION_FAILED" => "DNS address could not be found",
        "ERR_CONNECTION_REFUSED" => "Connection refused",
        "ERR_SOCKS_CONNECTION_FAILED" => "Could not reach this port on the environment",
        "ERR_CONNECTION_RESET" => "Connection was reset",
        "ERR_CONNECTION_CLOSED" => "Connection was closed",
        "ERR_CONNECTION_TIMED_OUT" | "ERR_TIMED_OUT" => "Connection timed out",
        "ERR_INTERNET_DISCONNECTED" => "No internet connection",
        "ERR_CERT_AUTHORITY_INVALID" => "Certificate authority is not trusted",
        "ERR_CERT_COMMON_NAME_INVALID" => "Certificate hostname mismatch",
        "ERR_CERT_DATE_INVALID" => "Certificate is expired or not yet valid",
        "ERR_TOO_MANY_REDIRECTS" => "Too many redirects",
        "" => "Network error",
        other => return other.to_owned(),
    };
    crate::i18n::t(friendly)
}

/// `projectDesktopNavStatus` with `truncatePreviewTitle`: what `preview.reportStatus` sends.
pub fn report_input(
    thread_id: &str,
    tab_id: &str,
    status: &NavStatus,
    back: bool,
    forward: bool,
) -> Option<Value> {
    let truncate = |title: &str| title.chars().take(512).collect::<String>();
    let nav_status = match status {
        NavStatus::Idle => return None,
        NavStatus::Loading { url, title } => {
            json!({"_tag": "Loading", "url": url, "title": truncate(title)})
        }
        NavStatus::Success { url, title } => {
            json!({"_tag": "Success", "url": url, "title": truncate(title)})
        }
        NavStatus::LoadFailed {
            url,
            title,
            code,
            description,
        } => json!({
            "_tag": "LoadFailed", "url": url, "title": truncate(title),
            "code": code, "description": description,
        }),
    };
    Some(json!({
        "threadId": thread_id,
        "tabId": tab_id,
        "navStatus": nav_status,
        "canGoBack": back,
        "canGoForward": forward,
    }))
}

/// `BrowserProfile`.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub incognito: bool,
}

/// `resolveBrowserProfiles`: Default and Incognito, then the user's own, deduplicated.
pub fn profiles(user: Option<&Value>) -> Vec<Profile> {
    let mut profiles = vec![
        Profile {
            id: "default".into(),
            name: "Default".into(),
            incognito: false,
        },
        Profile {
            id: "incognito".into(),
            name: "Incognito".into(),
            incognito: true,
        },
    ];
    for profile in user.and_then(Value::as_array).into_iter().flatten() {
        let (Some(id), Some(name)) = (
            profile.get("id").and_then(Value::as_str),
            profile.get("name").and_then(Value::as_str),
        ) else {
            continue;
        };
        if profiles.iter().any(|p| p.id == id) {
            continue;
        }
        profiles.push(Profile {
            id: id.to_owned(),
            name: name.to_owned(),
            incognito: false,
        });
    }
    profiles
}

/// `toBrowserDefaults().profileId`: the chosen default, unless it is missing or incognito.
pub fn default_profile_id(profiles: &[Profile], chosen: Option<&str>) -> String {
    profiles
        .iter()
        .find(|p| Some(p.id.as_str()) == chosen && !p.incognito)
        .map_or_else(|| "default".into(), |p| p.id.clone())
}

/// `BrowserHistoryEntry`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub url: String,
    pub last_visited_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// `BROWSER_HISTORY_MAX_ENTRIES_PER_PROJECT`, `BROWSER_HISTORY_MAX_PROJECTS`.
const HISTORY_PER_PROJECT: usize = 50;
const HISTORY_PROJECTS: usize = 20;

/// Recent URLs by project, newest first (`t3code:browser-history`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct History {
    pub by_project: BTreeMap<String, Vec<HistoryEntry>>,
}

/// `normalizeHistoryUrl`: credentials dropped.
fn history_url(raw: &str) -> Option<String> {
    let mut url = url::Url::parse(&normalize_url(raw).ok()?).ok()?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let url = url.to_string();
    (url.len() <= 2048).then_some(url)
}

impl History {
    pub fn record(&mut self, project: &str, raw: &str, at: i64) {
        let Some(url) = history_url(raw) else { return };
        let entries = self.by_project.entry(project.to_owned()).or_default();
        let title = entries
            .iter()
            .position(|entry| entry.url == url)
            .and_then(|index| entries.remove(index).title);
        entries.insert(
            0,
            HistoryEntry {
                url,
                last_visited_at: at,
                title,
            },
        );
        entries.truncate(HISTORY_PER_PROJECT);
        if self.by_project.len() > HISTORY_PROJECTS {
            let oldest = self
                .by_project
                .iter()
                .filter(|(key, _)| key.as_str() != project)
                .min_by_key(|(_, entries)| entries.first().map_or(0, |e| e.last_visited_at))
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.by_project.remove(&oldest);
            }
        }
    }

    pub fn set_title(&mut self, project: &str, raw: &str, title: &str) {
        let Some(url) = history_url(raw) else { return };
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        if let Some(entry) = self
            .by_project
            .get_mut(project)
            .and_then(|entries| entries.iter_mut().find(|entry| entry.url == url))
        {
            entry.title = Some(title.chars().take(512).collect());
        }
    }

    pub fn remove(&mut self, project: &str, url: &str) {
        if let Some(entries) = self.by_project.get_mut(project) {
            entries.retain(|entry| entry.url != url);
            if entries.is_empty() {
                self.by_project.remove(project);
            }
        }
    }

    /// The empty state's "Recently used": the eight newest.
    pub fn recent(&self, project: &str) -> Vec<HistoryEntry> {
        self.by_project
            .get(project)
            .map(|entries| entries.iter().take(8).cloned().collect())
            .unwrap_or_default()
    }
}

/// `PreviewRecentUrlCard`'s label: host, path, query and fragment.
pub fn recent_label(raw: &str) -> String {
    let Ok(url) = url::Url::parse(raw) else {
        return raw.to_owned();
    };
    let path = if url.path() == "/" { "" } else { url.path() };
    let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
    let fragment = url.fragment().map(|f| format!("#{f}")).unwrap_or_default();
    format!(
        "{}{path}{query}{fragment}",
        host_with_port(&url).unwrap_or_default()
    )
}

/// `PreviewableServer`.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalServer {
    pub host: String,
    pub port: u16,
    /// The URL that opens it, and its history key.
    pub url: String,
    /// `describeServer`.
    pub title: String,
    configured: bool,
}

/// `mergeServers` over a `DiscoveredLocalServerList`: configured script URLs first, then by port.
pub fn local_servers(list: Option<&Value>, configured: &[String]) -> Vec<LocalServer> {
    let probing = list
        .and_then(|l| l.get("configuredUrlProbing"))
        .and_then(Value::as_bool)
        == Some(true);
    let configured: Vec<(String, u16, String)> = configured
        .iter()
        .filter_map(|raw| {
            let url = url::Url::parse(raw).ok()?;
            if !matches!(url.scheme(), "http" | "https") {
                return None;
            }
            let host = url.host_str()?.to_owned();
            if !is_loopback_host(&host) {
                return None;
            }
            Some((host, url.port_or_known_default()?, url.to_string()))
        })
        .collect();
    let key = |host: &str, port: u16| {
        let host = host.to_ascii_lowercase();
        format!(
            "{}:{port}",
            if is_loopback_host(&host) {
                "loopback"
            } else {
                &host
            }
        )
    };
    let mut servers: Vec<LocalServer> = list
        .and_then(|l| l.get("servers"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|server| {
            let host = server.get("host")?.as_str()?.to_owned();
            let port = u16::try_from(server.get("port")?.as_u64()?).ok()?;
            let url = server.get("url")?.as_str()?.to_owned();
            let configured_url = configured
                .iter()
                .find(|(h, p, _)| key(h, *p) == key(&host, port))
                .map(|(_, _, url)| url.clone());
            let title = server
                .get("processName")
                .and_then(Value::as_str)
                .map_or_else(
                    || crate::i18n::t_ctx("Listening", "a local server is listening on a port"),
                    str::to_owned,
                );
            Some(LocalServer {
                host,
                port,
                url: match &configured_url {
                    Some(url) if !probing => url.clone(),
                    _ => url,
                },
                title,
                configured: configured_url.is_some(),
            })
        })
        .collect();
    servers.sort_by_key(|server| (!server.configured, server.port));
    servers
}

/// `artifactSiteSlug`: the page's host as a file-name part.
pub fn artifact_site_slug(raw: &str) -> String {
    const MAX: usize = 80;
    let Ok(url) = url::Url::parse(raw) else {
        return "site".into();
    };
    let host = url.host_str().unwrap_or_default().to_lowercase();
    let mut slug = String::new();
    for c in host.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(MAX).collect();
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { "site".into() } else { slug.to_owned() }
}

/// `browser-screenshot-<site>-<base36 millis>-<uuid prefix>`, as Electron names a capture.
pub fn screenshot_id(page_url: &str, millis: i64, uuid: &str) -> String {
    format!(
        "browser-screenshot-{}-{}-{}",
        artifact_site_slug(page_url),
        annotation::radix36(millis.max(0) as u64),
        uuid.chars().take(8).collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const DDG: &str = "https://duckduckgo.com/?q=%s";

    #[test]
    fn address_bar_input_follows_the_web() {
        let resolve = |input: &str| resolve_address_bar_input(input, DDG);
        assert_eq!(resolve("localhost:5173").unwrap(), "http://localhost:5173/");
        assert_eq!(resolve("127.0.0.1:3000/a?b").unwrap(), "http://127.0.0.1:3000/a?b");
        assert_eq!(resolve("example.com").unwrap(), "https://example.com/");
        assert_eq!(resolve("app.localhost").unwrap(), "http://app.localhost/");
        assert_eq!(resolve("https://x.dev/p").unwrap(), "https://x.dev/p");
        assert_eq!(resolve("rust lang").unwrap(), "https://duckduckgo.com/?q=rust%20lang");
        assert_eq!(resolve("hello").unwrap(), "https://duckduckgo.com/?q=hello");
        assert_eq!(resolve("mailto:a@b.c"), Err(UrlError));
        assert_eq!(resolve("javascript:alert(1)"), Err(UrlError));
        assert_eq!(resolve("myhost:8080").unwrap(), "https://myhost:8080/");
        assert_eq!(normalize_url(""), Err(UrlError));
        assert_eq!(normalize_url("ws://a"), Err(UrlError));
        assert_eq!(
            search_template("custom", "https://s.test/?q=%s"),
            "https://s.test/?q=%s"
        );
        assert_eq!(search_template("custom", "https://%s.test/"), DDG);
        assert_eq!(search_template("google", ""), "https://www.google.com/search?q=%s");
    }

    #[test]
    fn zoom_steps_through_the_levels() {
        assert_eq!(step_zoom(1.0, 1), 1.1);
        assert_eq!(step_zoom(1.0, -1), 0.9);
        assert_eq!(step_zoom(5.0, 1), 5.0);
        assert_eq!(step_zoom(0.25, -1), 0.25);
        assert_eq!(step_zoom(1.7, 0), 1.0);
        assert_eq!(snap_zoom(1.3), 1.25);
        assert_eq!(zoom_label(0.67), "67%");
        assert_eq!(artifact_site_slug("http://My.Site.example:5173/a"), "my-site-example");
        assert_eq!(artifact_site_slug("not a url"), "site");
        assert_eq!(screenshot_id("http://localhost/", 36, "abcdef123456"), "browser-screenshot-localhost-10-abcdef12");
    }

    #[test]
    fn tab_titles_fall_back_to_the_host() {
        assert_eq!(tab_title(&NavStatus::Idle), "Browser");
        let page = |title: &str| NavStatus::Success {
            url: "http://localhost:5173/x".into(),
            title: title.into(),
        };
        assert_eq!(tab_title(&page("Vite App")), "Vite App");
        assert_eq!(tab_title(&page("  ")), "localhost:5173");
    }

    #[test]
    fn server_events_apply_in_revision_order() {
        let mut thread = ThreadSessions::default();
        thread.reconcile(&json!({
            "sessions": [{"threadId": "t", "tabId": "tab_1", "navStatus": {"_tag": "Idle"},
                "canGoBack": false, "canGoForward": false, "updatedAt": ""}],
            "serverEpoch": "e1", "revision": 3,
        }));
        let navigated = json!({"type": "navigated", "threadId": "t", "tabId": "tab_1",
            "serverEpoch": "e1", "revision": 4, "createdAt": "",
            "snapshot": {"threadId": "t", "tabId": "tab_1", "canGoBack": true, "canGoForward": false,
                "navStatus": {"_tag": "Success", "url": "http://a/", "title": "A"}, "updatedAt": ""}});
        assert_eq!(thread.apply(&navigated), Applied::Changed);
        assert_eq!(thread.apply(&navigated), Applied::Ignored);
        assert_eq!(tab_title(&thread.sessions["tab_1"].nav_status), "A");
        let closed = json!({"type": "closed", "threadId": "t", "tabId": "tab_1",
            "serverEpoch": "e1", "revision": 5, "createdAt": ""});
        assert_eq!(thread.apply(&closed), Applied::Closed("tab_1".into()));
        let restarted = json!({"type": "closed", "tabId": "x", "serverEpoch": "e2", "revision": 1});
        assert_eq!(thread.apply(&restarted), Applied::Relist);
    }

    #[test]
    fn reports_carry_the_contract_shape() {
        let status = NavStatus::LoadFailed {
            url: "http://localhost:1/".into(),
            title: String::new(),
            code: -102,
            description: "ERR_CONNECTION_REFUSED".into(),
        };
        let input = report_input("t", "tab_1", &status, true, false).unwrap();
        assert_eq!(input["navStatus"]["_tag"], "LoadFailed");
        assert_eq!(input["canGoBack"], true);
        assert!(report_input("t", "tab_1", &NavStatus::Idle, false, false).is_none());
        assert_eq!(describe_error("ERR_CONNECTION_REFUSED"), "Connection refused");
        assert_eq!(describe_error(""), "Network error");
    }

    #[test]
    fn history_keeps_the_newest_first() {
        let mut history = History::default();
        history.record("p", "localhost:5173", 1);
        history.record("p", "http://user:pw@localhost:3000/a", 2);
        history.set_title("p", "localhost:5173", "Vite");
        history.record("p", "http://localhost:5173/", 3);
        let recent = history.recent("p");
        assert_eq!(recent[0].url, "http://localhost:5173/");
        assert_eq!(recent[0].title.as_deref(), Some("Vite"));
        assert_eq!(recent[1].url, "http://localhost:3000/a");
        assert_eq!(recent_label(&recent[1].url), "localhost:3000/a");
        history.remove("p", "http://localhost:3000/a");
        assert_eq!(history.recent("p").len(), 1);
    }

    #[test]
    fn local_servers_put_configured_ones_first() {
        let list = json!({"servers": [
            {"host": "localhost", "port": 5733, "url": "http://localhost:5733", "processName": "node-MainThread", "pid": 1, "terminal": null},
            {"host": "127.0.0.1", "port": 3774, "url": "http://127.0.0.1:3774", "processName": null, "pid": 2, "terminal": null},
            {"host": "localhost", "port": 9000, "url": "http://localhost:9000", "processName": "vite", "pid": 3, "terminal": null},
        ], "scannedAt": ""});
        let servers = local_servers(Some(&list), &["http://localhost:9000/app".into()]);
        let order: Vec<u16> = servers.iter().map(|s| s.port).collect();
        assert_eq!(order, [9000, 3774, 5733]);
        assert_eq!(servers[0].url, "http://localhost:9000/app");
        assert_eq!(servers[1].title, "Listening");
    }

    #[test]
    fn profiles_start_with_the_built_ins() {
        let user = json!([{"id": "work", "name": "Work", "kind": "persistent"}, {"id": "default", "name": "X"}]);
        let all = profiles(Some(&user));
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Default", "Incognito", "Work"]);
        assert_eq!(default_profile_id(&all, Some("work")), "work");
        assert_eq!(default_profile_id(&all, Some("incognito")), "default");
    }
}
