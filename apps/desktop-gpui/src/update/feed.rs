//! The feed electron-updater's `GenericProvider` reads: the channel file a platform asks for,
//! the `UpdateInfo` in it, the file an install downloads (`Provider.findFile`,
//! `MacUpdater.filterFilesForArch`), and whether it is an update (`AppUpdater.isUpdateAvailable`).

use super::semver;
use serde_json::Value;
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Mac,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

/// Node's `process.arch` for this build.
pub fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "arm" => "arm",
        other => other,
    }
}

/// `getCustomChannelName` plus `.yml`: `latest-linux.yml`, `nightly-linux-arm64.yml`,
/// `latest-mac.yml`, and plain `latest.yml` on Windows.
pub fn channel_file(channel: &str, platform: Platform, arch: &str) -> String {
    let suffix = match platform {
        Platform::Linux if arch == "x64" => "-linux".to_owned(),
        Platform::Linux => format!("-linux-{arch}"),
        Platform::Mac => "-mac".to_owned(),
        Platform::Windows => String::new(),
    };
    format!("{channel}{suffix}.yml")
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileInfo {
    pub url: String,
    pub sha512: String,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateInfo {
    pub version: String,
    pub files: Vec<FileInfo>,
    pub release_date: Option<String>,
    pub staging_percentage: Option<Value>,
    pub minimum_system_version: Option<String>,
}

/// An electron-updater error: its message and `ERR_UPDATER_*` code.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl std::fmt::Display for Failure {
    /// `describeUpdateErrorCause` of an electron-updater `newError`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Error [{}]: {}", self.code, self.message)
    }
}

/// `parseUpdateInfo` and `getFileList`: the files, or the legacy single `path`.
pub fn parse(raw: &str, channel_file: &str, channel_url: &str) -> Result<UpdateInfo, Failure> {
    let invalid = |reason: String| {
        Failure::new(
            "ERR_UPDATER_INVALID_UPDATE_INFO",
            format!("Cannot parse update info from {channel_file} in the latest release artifacts ({channel_url}): {reason}"),
        )
    };
    let value = super::yaml::parse(raw).map_err(invalid)?;
    let text = |key: &str| match value.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    };
    let version = text("version").ok_or_else(|| invalid("no version".into()))?;
    let file = |entry: &Value| -> Option<FileInfo> {
        Some(FileInfo {
            url: entry.get("url")?.as_str()?.to_owned(),
            sha512: entry.get("sha512").and_then(Value::as_str).unwrap_or_default().to_owned(),
            size: entry.get("size").and_then(Value::as_u64),
        })
    };
    let mut files: Vec<FileInfo> = value
        .get("files")
        .and_then(Value::as_array)
        .map(|files| files.iter().filter_map(file).collect())
        .unwrap_or_default();
    if files.is_empty()
        && let Some(path) = text("path")
    {
        files.push(FileInfo { url: path, sha512: text("sha512").unwrap_or_default(), size: None });
    }
    if files.is_empty() {
        return Err(Failure::new("ERR_UPDATER_NO_FILES_PROVIDED", format!("No files provided: {}", value)));
    }
    if let Some(missing) = files.iter().find(|f| f.sha512.is_empty()) {
        return Err(Failure::new(
            "ERR_UPDATER_NO_CHECKSUM",
            format!("Update info doesn't contain nor sha256 neither sha512 checksum: {}", missing.url),
        ));
    }
    Ok(UpdateInfo {
        version,
        files,
        release_date: text("releaseDate"),
        staging_percentage: value.get("stagingPercentage").cloned(),
        minimum_system_version: text("minimumSystemVersion"),
    })
}

/// `newBaseUrl`: a feed URL always ends in `/`, so files resolve beside the channel file.
pub fn base_url(feed: &str) -> Result<Url, String> {
    let mut url = Url::parse(feed).map_err(|e| format!("Invalid update feed URL {feed}: {e}"))?;
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

/// `newUrlFromBase`: `path` resolved against the feed, which keeps the feed's query.
pub fn resolve(base: &Url, path: &str) -> Result<Url, String> {
    let mut url = base.join(path).map_err(|e| format!("Invalid update file URL {path}: {e}"))?;
    if let Some(query) = base.query().filter(|q| !q.is_empty()) {
        url.set_query(Some(query));
    }
    Ok(url)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedFile {
    pub url: Url,
    pub info: FileInfo,
}

pub fn resolve_files(info: &UpdateInfo, base: &Url) -> Result<Vec<ResolvedFile>, String> {
    info.files
        .iter()
        .map(|file| Ok(ResolvedFile { url: resolve(base, &file.url)?, info: file.clone() }))
        .collect()
}

/// `findFile`: the first file with this extension naming this arch, else the first with the
/// extension, else (with `not`) the first without any of those extensions.
pub fn find_file<'a>(
    files: &'a [ResolvedFile],
    extension: &str,
    not: Option<&[&str]>,
    arch: &str,
) -> Option<&'a ResolvedFile> {
    let ends = |file: &ResolvedFile, ext: &str| {
        file.url.path().to_ascii_lowercase().ends_with(&format!(".{}", ext.to_ascii_lowercase()))
    };
    let matching: Vec<&ResolvedFile> = files.iter().filter(|f| ends(f, extension)).collect();
    if let Some(found) = matching
        .iter()
        .find(|f| f.url.path().contains(arch) || f.info.url.contains(arch))
        .or_else(|| matching.first())
    {
        return Some(found);
    }
    match not {
        None => files.first(),
        Some(not) => files.iter().find(|f| !not.iter().any(|ext| ends(f, ext))),
    }
}

/// `MacUpdater.filterFilesForArch`: Apple Silicon takes its own builds when the feed has them.
pub fn filter_mac_arch(files: Vec<ResolvedFile>, arm64_mac: bool) -> Vec<ResolvedFile> {
    let is_arm64 = |f: &ResolvedFile| f.url.path().contains("arm64") || f.info.url.contains("arm64");
    if arm64_mac && files.iter().any(is_arm64) {
        return files.into_iter().filter(is_arm64).collect();
    }
    files.into_iter().filter(|f| !is_arm64(f)).collect()
}

/// `isStagingMatch`: a rollout percentage admits the install whose id falls under it.
pub fn within_rollout(percentage: Option<&Value>, staging_id: &uuid::Uuid) -> bool {
    let Some(raw) = percentage else { return true };
    let parsed = match raw {
        Value::Number(n) => n.as_f64().map(f64::trunc),
        Value::String(s) => {
            let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
            digits.parse::<f64>().ok()
        }
        _ => None,
    };
    let Some(percentage) = parsed else { return true };
    let bytes = staging_id.as_bytes();
    let value = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    (value as f64 / u32::MAX as f64) < percentage / 100.
}

/// `checkIfUpdateSupported`: a release may require a newer OS than this one.
pub fn supported_on(minimum: Option<&str>, os_release: &str) -> bool {
    let (Some(minimum), Some(current)) = (minimum.and_then(semver::parse), semver::parse(os_release)) else {
        return true;
    };
    current >= minimum
}

/// `isUpdateAvailable`: a valid version that differs from this build, newer unless downgrades
/// are allowed.
pub fn is_update(info: &UpdateInfo, current: &str, allow_downgrade: bool) -> Result<bool, Failure> {
    let Some(latest) = semver::parse(&info.version) else {
        return Err(Failure::new(
            "ERR_UPDATER_INVALID_VERSION",
            format!(
                "This file could not be downloaded, or the latest version (from update server) does not have a valid semver version: \"{}\"",
                info.version
            ),
        ));
    };
    let Some(current) = semver::parse(current) else {
        return Ok(true);
    };
    Ok(latest > current || (allow_downgrade && latest < current))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = "version: 0.1.14\nfiles:\n  - url: T3-Code-x86_64.AppImage\n    sha512: AAA==\n    size: 3\n    blockMapSize: 2\n  - url: T3-Code-0.1.14-amd64.deb\n    sha512: BBB==\n    size: 4\npath: T3-Code-x86_64.AppImage\nsha512: AAA==\nreleaseDate: '2026-11-26T19:27:52.315Z'\n";

    #[test]
    fn names_each_platforms_channel_file() {
        assert_eq!(channel_file("latest", Platform::Linux, "x64"), "latest-linux.yml");
        assert_eq!(channel_file("nightly", Platform::Linux, "arm64"), "nightly-linux-arm64.yml");
        assert_eq!(channel_file("latest", Platform::Mac, "arm64"), "latest-mac.yml");
        assert_eq!(channel_file("nightly", Platform::Windows, "x64"), "nightly.yml");
    }

    #[test]
    fn reads_files_and_the_legacy_path() {
        let info = parse(FEED, "latest-linux.yml", "http://feed/latest-linux.yml").unwrap();
        assert_eq!(info.version, "0.1.14");
        assert_eq!(info.files.len(), 2);
        assert_eq!(info.files[1], FileInfo { url: "T3-Code-0.1.14-amd64.deb".into(), sha512: "BBB==".into(), size: Some(4) });
        let legacy = parse("version: 1.0.0\npath: app.exe\nsha512: CCC==\n", "latest.yml", "u").unwrap();
        assert_eq!(legacy.files, vec![FileInfo { url: "app.exe".into(), sha512: "CCC==".into(), size: None }]);
        assert_eq!(parse("version: 1.0.0\n", "latest.yml", "u").unwrap_err().code, "ERR_UPDATER_NO_FILES_PROVIDED");
        assert_eq!(parse("files:\n  - url: a\n", "latest.yml", "u").unwrap_err().code, "ERR_UPDATER_INVALID_UPDATE_INFO");
        assert_eq!(parse("version: 1.0.0\nfiles:\n  - url: a.exe\n", "latest.yml", "u").unwrap_err().code, "ERR_UPDATER_NO_CHECKSUM");
    }

    #[test]
    fn resolves_files_beside_the_feed_and_keeps_its_query() {
        let base = base_url("https://example.com/feed?token=1").unwrap();
        assert_eq!(base.as_str(), "https://example.com/feed/?token=1");
        assert_eq!(resolve(&base, "T3 Code.exe").unwrap().as_str(), "https://example.com/feed/T3%20Code.exe?token=1");
        assert_eq!(resolve(&base, "https://cdn.example.com/a.zip").unwrap().as_str(), "https://cdn.example.com/a.zip?token=1");
    }

    #[test]
    fn picks_the_file_an_install_takes() {
        let info = parse(FEED, "latest-linux.yml", "u").unwrap();
        let files = resolve_files(&info, &base_url("http://feed").unwrap()).unwrap();
        let appimage = find_file(&files, "AppImage", Some(&["rpm", "deb", "pacman"]), "x64").unwrap();
        assert_eq!(appimage.info.url, "T3-Code-x86_64.AppImage");
        let deb = find_file(&files, "deb", Some(&["AppImage", "rpm", "pacman"]), "x64").unwrap();
        assert_eq!(deb.info.url, "T3-Code-0.1.14-amd64.deb");
        assert_eq!(find_file(&files, "rpm", None, "x64").unwrap().info.url, "T3-Code-x86_64.AppImage");

        let mac = "version: 0.1.14\nfiles:\n  - url: T3-Code-0.1.14-arm64.zip\n    sha512: A\n  - url: T3-Code-0.1.14-arm64.dmg\n    sha512: B\n  - url: T3-Code-0.1.14-x64.zip\n    sha512: C\n  - url: T3-Code-0.1.14-x64.dmg\n    sha512: D\n";
        let files = resolve_files(&parse(mac, "latest-mac.yml", "u").unwrap(), &base_url("http://feed").unwrap()).unwrap();
        let arm = filter_mac_arch(files.clone(), true);
        assert_eq!(find_file(&arm, "zip", Some(&["pkg", "dmg"]), "arm64").unwrap().info.url, "T3-Code-0.1.14-arm64.zip");
        let intel = filter_mac_arch(files, false);
        assert_eq!(find_file(&intel, "zip", Some(&["pkg", "dmg"]), "x64").unwrap().info.url, "T3-Code-0.1.14-x64.zip");

        let win = "version: 0.1.14\nfiles:\n  - url: T3-Code-0.1.14-x64.exe\n    sha512: A\n  - url: T3-Code-0.1.14-arm64.exe\n    sha512: B\n";
        let files = resolve_files(&parse(win, "latest.yml", "u").unwrap(), &base_url("http://feed").unwrap()).unwrap();
        assert_eq!(find_file(&files, "exe", None, "arm64").unwrap().info.url, "T3-Code-0.1.14-arm64.exe");
    }

    #[test]
    fn offers_only_newer_valid_versions_unless_downgrading() {
        let info = |version: &str| UpdateInfo {
            version: version.into(),
            files: vec![],
            release_date: None,
            staging_percentage: None,
            minimum_system_version: None,
        };
        assert_eq!(is_update(&info("0.1.14"), "0.1.13", false), Ok(true));
        assert_eq!(is_update(&info("0.1.13"), "0.1.13", true), Ok(false));
        assert_eq!(is_update(&info("0.1.12"), "0.1.13", false), Ok(false));
        assert_eq!(is_update(&info("0.1.12"), "0.1.13", true), Ok(true));
        assert_eq!(is_update(&info("0.1.13"), "0.1.14-nightly.20261130.1", false), Ok(false));
        assert_eq!(is_update(&info("nope"), "0.1.13", false).unwrap_err().code, "ERR_UPDATER_INVALID_VERSION");
    }

    #[test]
    fn honours_rollouts_and_minimum_systems() {
        let id = uuid::Uuid::from_bytes([0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0x80, 0, 0, 0]);
        assert!(within_rollout(None, &id));
        assert!(within_rollout(Some(&Value::from(60)), &id));
        assert!(!within_rollout(Some(&Value::from(40)), &id));
        assert!(within_rollout(Some(&Value::from("60")), &id));
        assert!(within_rollout(Some(&Value::from("n/a")), &id));
        assert!(supported_on(Some("21.0.0"), "24.6.0"));
        assert!(!supported_on(Some("25.0.0"), "24.6.0"));
        assert!(!supported_on(Some("25.0.0"), "6.12.118+deb13-cloud-amd64"));
        assert!(supported_on(Some("25.0.0"), "6.12"));
    }
}
