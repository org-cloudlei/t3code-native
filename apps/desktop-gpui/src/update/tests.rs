//! The updater against a local fake feed: an HTTP server serving electron-builder's channel files
//! and update files, as `scripts/mock-update-server.ts` serves a release folder.

use super::download;
use super::feed::Platform;
use super::install;
use super::machine::{ErrorContext, Status};
use super::package::Kind;
use super::service::{Action, Admission, Core, Env, run_check};
use base64::Engine as _;
use sha2::Digest as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use url::Url;

struct FakeFeed {
    base: Url,
    requests: Arc<AtomicUsize>,
}

/// Serves `routes` (path to body) over HTTP/1.1; anything else is a 404.
async fn serve(routes: HashMap<String, Vec<u8>>) -> FakeFeed {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = Url::parse(&format!("http://{}/feed/", listener.local_addr().expect("addr"))).expect("url");
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let routes = routes.clone();
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buffer[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&request);
                let path = text.split_whitespace().nth(1).unwrap_or_default();
                let path = path.split('?').next().unwrap_or_default();
                let (status, body) = match routes.get(path) {
                    Some(body) => ("200 OK", body.clone()),
                    None => ("404 Not Found", b"missing".to_vec()),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            });
        }
    });
    FakeFeed { base, requests }
}

fn sha512(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(sha2::Sha512::digest(bytes))
}

fn linux_feed(version: &str, appimage: &[u8], sha: &str) -> String {
    format!(
        "version: {version}\nfiles:\n  - url: T3-Code-x86_64.AppImage\n    sha512: {sha}\n    size: {}\n    blockMapSize: 9\n  - url: T3-Code-{version}-amd64.deb\n    sha512: {}\n    size: 3\npath: T3-Code-x86_64.AppImage\nsha512: {sha}\nreleaseDate: '2026-12-01T00:00:00.000Z'\n",
        appimage.len(),
        sha512(b"deb"),
    )
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("t3-updater-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("scratch");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn env(feed: Option<Url>, dir: &Path, version: &str) -> Env {
    Env {
        app_version: version.into(),
        platform: Platform::Linux,
        app_arch: "x64".into(),
        host_arch: "x64".into(),
        kind: Kind::AppImage(dir.join("T3-Code-x86_64.AppImage")),
        feed,
        cache: Some(dir.join("cache")),
        runtime: dir.join("runtime"),
        packaged: true,
        disabled_by_env: false,
        os_release: None,
    }
}

fn configured(env: Env, saved: Option<&str>) -> Core {
    let mut core = Core::new(env, saved.map(str::to_owned));
    core.persist = |_| Ok(());
    core.configure();
    core
}

async fn check(core: &mut Core, allow_downgrade: bool) {
    let target = core.check_target();
    let outcome = run_check(download::http(), target, core.env.app_version.clone(), allow_downgrade, None).await;
    core.finish_check(outcome, "2026-12-01T00:00:01.000Z");
}

#[tokio::test]
async fn checks_downloads_verifies_and_queues_the_install() {
    let appimage = b"the next AppImage".repeat(1000);
    let fake = serve(HashMap::from([
        ("/feed/latest-linux.yml".into(), linux_feed("0.1.14", &appimage, &sha512(&appimage)).into_bytes()),
        ("/feed/T3-Code-x86_64.AppImage".into(), appimage.clone()),
    ]))
    .await;
    let scratch = Scratch::new();
    let mut core = configured(env(Some(fake.base.clone()), &scratch.0, "0.1.13"), None);
    assert!(core.configured);
    assert_eq!((core.state.status, core.state.channel.as_str()), (Status::Idle, "latest"));

    assert!(core.begin_check(true, "2026-12-01T00:00:00.000Z").is_some());
    assert_eq!(core.state.status, Status::Checking);
    assert!(core.begin_check(true, "again").is_none(), "one action at a time");
    check(&mut core, false).await;
    core.finish_action(Action::Check);
    assert_eq!(core.state.status, Status::Available);
    assert_eq!(core.state.available_version.as_deref(), Some("0.1.14"));

    assert_eq!(core.admit_download(), Admission::Admitted);
    let (info, file, extension) = core.start_download().expect("on offer").expect("a file");
    assert_eq!((file.info.url.as_str(), extension), ("T3-Code-x86_64.AppImage", "AppImage"));
    assert_eq!(core.state.status, Status::Downloading);
    let mut percents = Vec::new();
    let cache = core.env.cache.clone().expect("cache");
    let downloaded = download::download(&download::http(), &cache, &file, extension, |p| percents.push(p)).await;
    assert_eq!(percents.last().copied(), Some(100.));
    assert!(percents.windows(2).all(|w| w[0] < w[1]));
    for percent in percents {
        core.progress(percent);
    }
    let path = downloaded.clone().expect("verified");
    assert_eq!(path, cache.join("pending").join("T3-Code-x86_64.AppImage"));
    assert_eq!(std::fs::read(&path).expect("file"), appimage);
    let record: serde_json::Value = serde_json::from_slice(&std::fs::read(cache.join("pending/update-info.json")).expect("info")).expect("json");
    assert_eq!(record, serde_json::json!({"fileName": "T3-Code-x86_64.AppImage", "sha512": sha512(&appimage), "isAdminRightsRequired": false}));
    assert!(core.finish_download(&info.version, downloaded));
    core.finish_action(Action::Download);
    assert_eq!(core.state.status, Status::Downloaded);
    assert_eq!(core.state.downloaded_version.as_deref(), Some("0.1.14"));

    // A later launch reuses the verified file instead of fetching it again.
    let before = fake.requests.load(Ordering::SeqCst);
    let again = download::download(&download::http(), &cache, &file, extension, |_| {}).await;
    assert_eq!(again.as_ref().ok(), Some(&path));
    assert_eq!(fake.requests.load(Ordering::SeqCst), before);

    // A re-check that finds the same release leaves the download on offer.
    assert!(core.begin_check(true, "t").is_some());
    assert_eq!(core.state.status, Status::Downloaded);
    check(&mut core, false).await;
    core.finish_action(Action::Check);
    assert_eq!(core.state.status, Status::Downloaded);

    let _queue = install::QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(core.admit_install(Some("0.1.13")), Admission::Refused);
    assert_eq!(core.admit_install(Some("0.1.14")), Admission::Admitted);
    assert!(core.begin_install().is_ok());
    assert!(core.quitting);
    assert!(core.env.runtime.join(install::RESTART_MARKER).exists());
    assert_eq!(install::not_applied_version(&core.env.runtime, "0.1.13").as_deref(), Some("0.1.14"));
    install::cancel(&core.env.runtime);
    assert!(!install::run_pending());
}

#[tokio::test]
async fn a_corrupt_download_is_rejected_and_stays_retryable() {
    let appimage = b"tampered".to_vec();
    let fake = serve(HashMap::from([
        ("/feed/latest-linux.yml".into(), linux_feed("0.1.14", &appimage, &sha512(b"original")).into_bytes()),
        ("/feed/T3-Code-x86_64.AppImage".into(), appimage),
    ]))
    .await;
    let scratch = Scratch::new();
    let mut core = configured(env(Some(fake.base.clone()), &scratch.0, "0.1.13"), None);
    core.begin_check(true, "t0");
    check(&mut core, false).await;
    core.finish_action(Action::Check);
    assert_eq!(core.admit_download(), Admission::Admitted);
    let (info, file, extension) = core.start_download().expect("offer").expect("file");
    let cache = core.env.cache.clone().expect("cache");
    let result = download::download(&download::http(), &cache, &file, extension, |_| {}).await;
    let failure = result.clone().expect_err("checksum");
    assert_eq!(failure.code, "ERR_CHECKSUM_MISMATCH");
    assert!(failure.message.starts_with(&format!("sha512 checksum mismatch, expected {}, got ", sha512(b"original"))));
    assert_eq!(std::fs::read_dir(cache.join("pending")).expect("pending").count(), 0);
    assert!(!core.finish_download(&info.version, result));
    assert_eq!(core.state.status, Status::Available);
    assert_eq!(core.state.error_context, Some(ErrorContext::Download));
    assert!(core.state.can_retry);
    assert!(core
        .state
        .message
        .as_deref()
        .is_some_and(|m| m.starts_with("Electron updater failed to download the update on channel latest. Error [ERR_CHECKSUM_MISMATCH]: sha512 checksum mismatch")));
}

#[tokio::test]
async fn reports_up_to_date_missing_feeds_and_bad_versions() {
    let fake = serve(HashMap::from([
        ("/feed/latest-linux.yml".into(), linux_feed("0.1.13", b"x", &sha512(b"x")).into_bytes()),
        ("/feed/nightly-linux.yml".into(), b"version: not-semver\npath: a.AppImage\nsha512: x\n".to_vec()),
    ]))
    .await;
    let scratch = Scratch::new();
    let mut current = configured(env(Some(fake.base.clone()), &scratch.0, "0.1.13"), None);
    current.begin_check(true, "t0");
    check(&mut current, false).await;
    assert_eq!(current.state.status, Status::UpToDate);

    let mut arm = configured(Env { app_arch: "arm64".into(), ..env(Some(fake.base.clone()), &scratch.0, "0.1.13") }, None);
    arm.begin_check(true, "t0");
    let outcome = run_check(download::http(), arm.check_target(), "0.1.13".into(), false, None).await;
    assert_eq!(outcome.clone().expect_err("no arm64 feed").code, "ERR_UPDATER_CHANNEL_FILE_NOT_FOUND");
    arm.finish_check(outcome, "t1");
    assert_eq!(arm.state.status, Status::Error);
    assert_eq!(arm.state.error_context, Some(ErrorContext::Check));
    assert_eq!(arm.state.message.as_deref(), Some("Electron updater failed to check for updates on channel latest."));

    let outcome = run_check(download::http(), Some((fake.base.clone(), "nightly-linux.yml".into())), "0.1.13".into(), false, None).await;
    assert_eq!(outcome.expect_err("bad version").code, "ERR_UPDATER_INVALID_VERSION");
}

#[tokio::test]
async fn crosses_tracks_only_through_a_switch_and_never_below_its_floor() {
    let nightly = "0.1.14-nightly.20261201.1";
    let fake = serve(HashMap::from([
        ("/feed/nightly-linux.yml".into(), linux_feed(nightly, b"n", &sha512(b"n")).into_bytes()),
        ("/feed/latest-linux.yml".into(), linux_feed("0.1.13", b"s", &sha512(b"s")).into_bytes()),
    ]))
    .await;
    let scratch = Scratch::new();

    // A Stable build saved to Nightly outside a switch offers nothing and says why.
    let mut stable = configured(env(Some(fake.base.clone()), &scratch.0, "0.1.13"), Some("nightly"));
    stable.begin_check(true, "t0");
    check(&mut stable, false).await;
    stable.finish_action(Action::Check);
    assert_eq!(stable.state.status, Status::Error);
    assert_eq!(stable.state.track_mismatch.as_deref(), Some("latest"));

    // The switch sets its checked release as the floor and finds it.
    assert_eq!(stable.begin_channel("nightly", Some(nightly.into())), Ok(false));
    assert_eq!(stable.state.status, Status::Idle);
    stable.begin_check(false, "t1");
    check(&mut stable, true).await;
    stable.finish_action(Action::Channel);
    assert_eq!(stable.state.available_version.as_deref(), Some(nightly));

    // A floor above what the feed has offers nothing.
    assert_eq!(stable.begin_channel("nightly", Some("0.1.14-nightly.20261202.1".into())), Ok(false));
    stable.begin_check(false, "t2");
    check(&mut stable, true).await;
    stable.finish_action(Action::Channel);
    assert_eq!(stable.state.status, Status::UpToDate);

    // A Nightly build switching back to Stable takes the older Stable release as a downgrade.
    let mut night = configured(env(Some(fake.base.clone()), &scratch.0, "0.1.14-nightly.20261201.5"), None);
    assert_eq!(night.state.channel, "nightly");
    assert_eq!(night.begin_channel("latest", Some("0.1.13".into())), Ok(false));
    night.begin_check(false, "t3");
    check(&mut night, true).await;
    night.finish_action(Action::Channel);
    assert_eq!(night.state.available_version.as_deref(), Some("0.1.13"));
    assert_eq!(night.state.status, Status::Available);

    // Staying put on the build's own track changes nothing; an action in progress refuses.
    let mut same = configured(env(Some(fake.base.clone()), &scratch.0, "0.1.13"), None);
    assert_eq!(same.begin_channel("latest", None), Ok(true));
    same.begin_check(true, "t4");
    assert!(same.begin_channel("nightly", None).is_err_and(|e| e.contains("while an update check action is in progress")));
}

#[test]
fn explains_why_updates_are_off() {
    let dir = Path::new("/nonexistent");
    let feed = Url::parse("http://localhost:3000/").ok();
    let reason = |env: Env| env.disabled_reason();
    assert_eq!(
        reason(env(None, dir, "0.1.13")).as_deref(),
        Some("Automatic updates are not available because no update feed is configured.")
    );
    assert_eq!(
        reason(Env { packaged: false, ..env(feed.clone(), dir, "0.1.13") }).as_deref(),
        Some("Automatic updates are only available in packaged production builds.")
    );
    assert_eq!(
        reason(Env { disabled_by_env: true, ..env(feed.clone(), dir, "0.1.13") }).as_deref(),
        Some("Automatic updates are disabled by the T3CODE_DISABLE_AUTO_UPDATE setting.")
    );
    assert_eq!(
        reason(Env { kind: Kind::Unmanaged, ..env(feed.clone(), dir, "0.1.13") }).as_deref(),
        Some("Automatic updates on Linux require the AppImage or the .deb package.")
    );
    assert_eq!(reason(Env { kind: Kind::Deb, ..env(feed.clone(), dir, "0.1.13") }), None);

    let off = configured(env(None, dir, "0.1.13"), None);
    assert!(!off.configured);
    assert_eq!((off.state.enabled, off.state.status), (false, Status::Disabled));
    assert_eq!(off.state.message.as_deref(), Some("Automatic updates are not available because no update feed is configured."));
}
