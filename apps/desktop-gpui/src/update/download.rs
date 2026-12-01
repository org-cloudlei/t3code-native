//! Fetching the feed and the update file the way electron-updater does: `GenericProvider`'s
//! channel file request, `executeDownload` into `<cache>/<updaterCacheDirName>/pending`, the
//! sha512 check of `DigestTransform`, and `DownloadedUpdateHelper`'s `update-info.json`, which lets
//! a later launch reuse a verified download.

use super::feed::{self, Failure, ResolvedFile, UpdateInfo};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha512};
use std::path::{Path, PathBuf};
use url::Url;

/// `getAppCacheDir()` joined with the feed's `updaterCacheDirName`.
pub fn cache_dir(name: &str) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("T3CODE_UPDATER_CACHE_DIR") {
        return Some(PathBuf::from(dir));
    }
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(|| Some(dirs::home_dir()?.join("AppData").join("Local")))
    } else if cfg!(target_os = "macos") {
        Some(dirs::home_dir()?.join("Library").join("Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| Some(dirs::home_dir()?.join(".cache")))
    }?;
    Some(base.join(name))
}

pub fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!(env!("T3_DISPLAY_NAME"), "/", env!("T3_APP_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_default()
}

fn http_failure(code: &'static str, url: &Url, status: reqwest::StatusCode) -> Failure {
    Failure::new(code, format!("HttpError: {} \"method: GET url: {url}\"", status.as_u16()))
}

/// `GenericProvider.getLatestVersion`: three more tries while the server refuses connections.
pub async fn fetch_info(http: &reqwest::Client, base: &Url, channel_file: &str) -> Result<UpdateInfo, Failure> {
    let url = feed::resolve(base, channel_file).map_err(|e| Failure::new("ERR_UPDATER_INVALID_UPDATE_INFO", e))?;
    let mut attempt = 0u64;
    let response = loop {
        match http.get(url.clone()).send().await {
            Ok(response) => break response,
            Err(error) if error.is_connect() && attempt < 3 => {
                tokio::time::sleep(std::time::Duration::from_millis(1000 * attempt)).await;
                attempt += 1;
            }
            Err(error) => return Err(Failure::new("ERR_UPDATER_REQUEST_FAILED", error.to_string())),
        }
    };
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        let error = http_failure("ERR_UPDATER_CHANNEL_FILE_NOT_FOUND", &url, status);
        return Err(Failure::new(error.code, format!("Cannot find channel \"{channel_file}\" update info: {}", error.message)));
    }
    if !status.is_success() {
        return Err(http_failure("HTTP_ERROR", &url, status));
    }
    let body = response.text().await.map_err(|e| Failure::new("ERR_UPDATER_REQUEST_FAILED", e.to_string()))?;
    feed::parse(&body, channel_file, url.as_str())
}

/// `DownloadedUpdateHelper`'s record of the verified download.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedInfo {
    file_name: Option<String>,
    sha512: String,
    #[serde(default)]
    is_admin_rights_required: bool,
}

fn pending(cache: &Path) -> PathBuf {
    cache.join("pending")
}

fn info_file(cache: &Path) -> PathBuf {
    pending(cache).join("update-info.json")
}

/// `emptyDir(cacheDirForPendingUpdate)`.
fn clear_pending(cache: &Path) {
    let dir = pending(cache);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        }
    }
}

/// `getCacheUpdateFileName`: the URL's file name when it has the extension, else the feed's.
pub fn update_file_name(file: &ResolvedFile, extension: &str) -> String {
    let path = file.url.path();
    let decoded = percent_decode(path);
    let base = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
    if decoded.to_ascii_lowercase().ends_with(&format!(".{}", extension.to_ascii_lowercase())) {
        base(&decoded)
    } else {
        base(&file.info.url)
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = text.get(i + 1..i + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The base64 SHA-512 electron-builder writes into feeds.
pub fn sha512_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha512::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(base64::engine::general_purpose::STANDARD.encode(hasher.finalize()))
}

/// `getValidCachedUpdateFile`: a download an earlier launch verified, still matching this file.
pub fn cached(cache: &Path, file: &ResolvedFile) -> Option<PathBuf> {
    let text = std::fs::read(info_file(cache)).ok()?;
    let Ok(info) = serde_json::from_slice::<CachedInfo>(&text) else {
        clear_pending(cache);
        return None;
    };
    let Some(name) = info.file_name.filter(|n| !n.is_empty() && !n.contains(['/', '\\'])) else {
        clear_pending(cache);
        return None;
    };
    if info.sha512 != file.info.sha512 {
        clear_pending(cache);
        return None;
    }
    let path = pending(cache).join(name);
    if !path.exists() {
        return None;
    }
    if sha512_file(&path).ok().as_deref() != Some(file.info.sha512.as_str()) {
        clear_pending(cache);
        return None;
    }
    Some(path)
}

/// `createTempUpdateFile`: a fresh name beside the final one.
fn temp_file(dir: &Path, name: &str) -> PathBuf {
    let mut path = dir.join(name);
    let mut counter = 0;
    while path.exists() {
        path = dir.join(format!("{counter}-{name}"));
        counter += 1;
    }
    path
}

/// Downloads `file` (or reuses a verified earlier download) and returns its path. `progress`
/// hears whole percents as they change.
pub async fn download(
    http: &reqwest::Client,
    cache: &Path,
    file: &ResolvedFile,
    extension: &str,
    mut progress: impl FnMut(f64) + Send,
) -> Result<PathBuf, Failure> {
    let io = |e: std::io::Error| Failure::new("ERR_UPDATER_DOWNLOAD_FAILED", e.to_string());
    // Hashing an earlier download reads the whole file; keep it off the async workers.
    let (owned_cache, owned_file) = (cache.to_owned(), file.clone());
    if let Ok(Some(path)) = tokio::task::spawn_blocking(move || cached(&owned_cache, &owned_file)).await {
        return Ok(path);
    }
    let dir = pending(cache);
    std::fs::create_dir_all(&dir).map_err(io)?;
    let name = update_file_name(file, extension);
    if name.is_empty() {
        return Err(Failure::new("ERR_UPDATER_INVALID_UPDATE_INFO", format!("No file name in {}", file.url)));
    }
    let target = dir.join(&name);
    let temp = temp_file(&dir, &format!("temp-{name}"));
    let result = async {
        let mut response = http
            .get(file.url.clone())
            .send()
            .await
            .map_err(|e| Failure::new("ERR_UPDATER_DOWNLOAD_FAILED", e.to_string()))?;
        if !response.status().is_success() {
            return Err(http_failure("HTTP_ERROR", &file.url, response.status()));
        }
        let total = response.content_length().or(file.info.size).filter(|t| *t > 0);
        let mut out = std::io::BufWriter::new(std::fs::File::create(&temp).map_err(io)?);
        let mut hasher = Sha512::new();
        let mut received = 0u64;
        let mut reported = -1i64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| Failure::new("ERR_UPDATER_DOWNLOAD_FAILED", e.to_string()))?
        {
            hasher.update(&chunk);
            std::io::Write::write_all(&mut out, &chunk).map_err(io)?;
            received += chunk.len() as u64;
            if let Some(total) = total {
                let percent = (received as f64 / total as f64 * 100.).min(100.);
                if percent.floor() as i64 > reported {
                    reported = percent.floor() as i64;
                    progress(percent);
                }
            }
        }
        std::io::Write::flush(&mut out).map_err(io)?;
        drop(out);
        let actual = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
        if actual != file.info.sha512 {
            return Err(Failure::new(
                "ERR_CHECKSUM_MISMATCH",
                format!("sha512 checksum mismatch, expected {}, got {actual}", file.info.sha512),
            ));
        }
        #[cfg(unix)]
        if extension == "AppImage" {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).map_err(io)?;
        }
        std::fs::rename(&temp, &target).map_err(io)?;
        let info = CachedInfo { file_name: Some(name.clone()), sha512: file.info.sha512.clone(), is_admin_rights_required: false };
        let json = serde_json::to_vec(&info).map_err(|e| Failure::new("ERR_UPDATER_DOWNLOAD_FAILED", e.to_string()))?;
        std::fs::write(info_file(cache), json).map_err(io)?;
        Ok(target.clone())
    }
    .await;
    if result.is_err() {
        clear_pending(cache);
        let _ = std::fs::remove_file(&temp);
    }
    result
}
