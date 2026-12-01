//! The desktop updater (`apps/desktop/src/updates/DesktopUpdates.ts`): checks, downloads and
//! installs against the feed electron-updater reads, with the same reservations, release floor and
//! track rules. `Core` makes every decision and holds no IO, so tests drive it against a feed;
//! `Updater` runs the feed and download requests on the client's runtime.

use super::download;
use super::feed::{self, Failure, Platform, ResolvedFile, UpdateInfo};
use super::install;
use super::machine::{ErrorContext, State, Status};
use super::package::{self, Kind};
use super::semver::{self, channel_of};
use gpui_kit::*;
use std::cmp::Ordering;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;
use url::Url;

const STARTUP_DELAY: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Check,
    Download,
    Install,
    Channel,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Check => "check",
            Action::Download => "download",
            Action::Install => "install",
            Action::Channel => "channel",
        }
    }
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

/// What the updater knows about this install (`DesktopEnvironment`, `DesktopConfig`).
#[derive(Clone, Debug)]
pub struct Env {
    pub app_version: String,
    pub platform: Platform,
    pub app_arch: String,
    pub host_arch: String,
    pub kind: Kind,
    pub feed: Option<Url>,
    pub cache: Option<PathBuf>,
    pub runtime: PathBuf,
    pub packaged: bool,
    pub disabled_by_env: bool,
    pub os_release: Option<String>,
}

impl Env {
    pub fn current() -> Self {
        let app_arch = feed::node_arch().to_owned();
        let config = package::feed_config();
        // `T3CODE_DESKTOP_MOCK_UPDATES` points a packaged build at `scripts/mock-update-server.ts`.
        let mock = env_flag("T3CODE_DESKTOP_MOCK_UPDATES").then(|| {
            let port = std::env::var("T3CODE_DESKTOP_MOCK_UPDATE_SERVER_PORT").ok().and_then(|p| p.parse::<u16>().ok()).unwrap_or(3000);
            format!("http://localhost:{port}")
        });
        let feed = mock.or_else(|| config.as_ref().map(|c| c.url.clone())).and_then(|url| feed::base_url(&url).ok());
        let cache_name = config.map_or_else(|| env!("T3_UPDATER_CACHE_DIR_NAME").to_owned(), |c| c.cache_dir_name);
        Self {
            host_arch: host_arch(&app_arch),
            app_arch,
            app_version: env!("T3_APP_VERSION").to_owned(),
            platform: Platform::current(),
            kind: package::kind(),
            feed,
            cache: download::cache_dir(&cache_name),
            runtime: install::runtime_dir(),
            packaged: package::resources().is_some(),
            disabled_by_env: env_flag("T3CODE_DISABLE_AUTO_UPDATE"),
            os_release: os_release(),
        }
    }

    /// `getAutoUpdateDisabledReason`.
    pub fn disabled_reason(&self) -> Option<String> {
        let reason = if self.feed.is_none() {
            "Automatic updates are not available because no update feed is configured."
        } else if !self.packaged {
            "Automatic updates are only available in packaged production builds."
        } else if self.disabled_by_env {
            "Automatic updates are disabled by the T3CODE_DISABLE_AUTO_UPDATE setting."
        } else if self.platform == Platform::Linux && !matches!(self.kind, Kind::AppImage(_) | Kind::Deb) {
            "Automatic updates on Linux require the AppImage or the .deb package."
        } else {
            return None;
        };
        Some(reason.to_owned())
    }

    /// The file this install's updater downloads (`doDownloadUpdate` of each updater).
    fn pick(&self, files: Vec<ResolvedFile>) -> Result<(ResolvedFile, &'static str), Failure> {
        let arch = self.app_arch.as_str();
        let found = match self.kind {
            Kind::AppImage(_) => feed::find_file(&files, "AppImage", Some(&["rpm", "deb", "pacman"]), arch).map(|f| (f.clone(), "AppImage")),
            Kind::Deb => feed::find_file(&files, "deb", Some(&["AppImage", "rpm", "pacman"]), arch).map(|f| (f.clone(), "deb")),
            Kind::Nsis => feed::find_file(&files, "exe", None, arch).map(|f| (f.clone(), "exe")),
            Kind::MacApp(_) => {
                let files = feed::filter_mac_arch(files, self.app_arch == "arm64" || self.host_arch == "arm64");
                return feed::find_file(&files, "zip", Some(&["pkg", "dmg"]), arch)
                    .filter(|f| f.url.path().to_ascii_lowercase().ends_with(".zip"))
                    .map(|f| (f.clone(), "zip"))
                    .ok_or_else(|| Failure::new("ERR_UPDATER_ZIP_FILE_NOT_FOUND", "ZIP file not provided"));
            }
            Kind::Unmanaged => None,
        };
        found.ok_or_else(|| Failure::new("ERR_UPDATER_NO_FILES_PROVIDED", "No files provided"))
    }
}

/// Apple Silicon running this Intel build under Rosetta reports `arm64`.
fn host_arch(app_arch: &str) -> String {
    #[cfg(target_os = "macos")]
    if app_arch == "x64"
        && std::process::Command::new("sysctl")
            .args(["-n", "sysctl.proc_translated"])
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "1")
    {
        return "arm64".into();
    }
    app_arch.to_owned()
}

/// `os.release()`.
fn os_release() -> Option<String> {
    #[cfg(unix)]
    {
        // SAFETY: uname fills the zeroed struct it is given.
        let mut name: libc::utsname = unsafe { std::mem::zeroed() };
        if unsafe { libc::uname(&mut name) } != 0 {
            return None;
        }
        // SAFETY: uname NUL-terminates `release`.
        let release = unsafe { std::ffi::CStr::from_ptr(name.release.as_ptr()) };
        Some(release.to_string_lossy().into_owned())
    }
    #[cfg(not(unix))]
    None
}

/// `trackMismatchMessage`: English for older renderers; clients localize `trackMismatch`.
fn track_mismatch_message(build: &str, saved: &str) -> String {
    let label = |c: &str| if c == "nightly" { "Nightly" } else { "Stable" };
    format!(
        "This {} build can't update from the {} track on its own. Switch the update track back to {}, or use Review beside Update track to retry the switch to {}.",
        label(build),
        label(saved),
        label(build),
        label(saved)
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Admitted,
    Refused,
    WaitForCheck,
}

/// What a check found: the feed's info, and whether it is an update for this build.
pub type CheckOutcome = Result<(UpdateInfo, bool), Failure>;

pub struct Core {
    pub state: State,
    pub env: Env,
    pub configured: bool,
    pub active: Option<Action>,
    pub quitting: bool,
    /// The release a track switch's database check cleared: nothing older is offered after it.
    floor: Option<String>,
    /// electron-updater's `updateInfoAndProvider`: what the last successful check read.
    offer: Option<UpdateInfo>,
    pub downloaded_file: Option<PathBuf>,
    /// Saves the track (`DesktopAppSettings.setUpdateChannel`).
    pub persist: fn(&str) -> std::io::Result<()>,
}

fn save_channel(channel: &str) -> std::io::Result<()> {
    let mut settings = crate::exposure::Settings::load();
    settings.update_channel = Some(channel.to_owned());
    settings.save()
}

impl Core {
    pub fn new(env: Env, saved_channel: Option<String>) -> Self {
        let channel = saved_channel.unwrap_or_else(|| channel_of(&env.app_version).to_owned());
        let state = State::initial(&env.app_version, &env.host_arch, &env.app_arch, &channel);
        Self {
            state,
            env,
            configured: false,
            active: None,
            quitting: false,
            floor: None,
            offer: None,
            downloaded_file: None,
            persist: save_channel,
        }
    }

    /// `configure`: the saved track, the last install's outcome, and whether updates run here.
    pub fn configure(&mut self) {
        let disabled = self.env.disabled_reason();
        let not_applied = install::not_applied_version(&self.env.runtime, &self.env.app_version);
        self.state = State { not_applied_version: not_applied, ..self.base_state(&self.state.channel.clone(), disabled.clone()) };
        self.configured = disabled.is_none();
    }

    fn base_state(&self, channel: &str, disabled: Option<String>) -> State {
        let enabled = disabled.is_none();
        State {
            enabled,
            status: if enabled { Status::Idle } else { Status::Disabled },
            message: disabled,
            not_applied_version: self.state.not_applied_version.clone(),
            ..State::initial(&self.env.app_version, &self.env.host_arch, &self.env.app_arch, channel)
        }
    }

    pub fn disabled_reason(&self) -> Option<String> {
        self.env.disabled_reason()
    }

    /// The saved track's build, never below the floor; without one, only on this build's track.
    fn offerable(&self, version: &str) -> bool {
        channel_of(version) == self.state.channel
            && match &self.floor {
                Some(floor) => semver::compare(version, floor) != Ordering::Less,
                None => channel_of(&self.env.app_version) == self.state.channel,
            }
    }

    /// Without a release floor, a build on another track than its saved one never offers anything.
    fn no_offer_state(&self, checked_at: &str) -> State {
        let build = channel_of(&self.env.app_version);
        if self.floor.is_some() || build == self.state.channel {
            return self.state.on_no_update(checked_at);
        }
        self.state.on_check_failure(&track_mismatch_message(build, &self.state.channel), checked_at, Some(build))
    }

    /// The channel file's location for the saved track.
    pub fn check_target(&self) -> Option<(Url, String)> {
        let base = self.env.feed.clone()?;
        Some((base, feed::channel_file(&self.state.channel, self.env.platform, &self.env.app_arch)))
    }

    /// `checkForUpdates` up to the request: `None` when no check runs.
    pub fn begin_check(&mut self, acquire: bool, checked_at: &str) -> Option<State> {
        if self.quitting || !self.configured {
            return None;
        }
        if matches!(self.state.status, Status::Disabled | Status::Downloading) {
            return None;
        }
        if acquire {
            if self.active.is_some() {
                return None;
            }
            self.active = Some(Action::Check);
        }
        let prior = self.state.clone();
        // An offer stays on screen while re-checking, so finding it again changes nothing.
        if !self.state.is_offered() {
            self.state = self.state.on_check_start(checked_at);
        }
        Some(prior)
    }

    fn check_failed_message(&self) -> String {
        format!("Electron updater failed to check for updates on channel {}.", self.state.channel)
    }

    /// The `update-available` and `update-not-available` handlers, or the check's failure.
    pub fn finish_check(&mut self, outcome: CheckOutcome, checked_at: &str) {
        match outcome {
            Ok((info, available)) => self.apply_found(info, available, checked_at),
            Err(failure) => {
                eprintln!("desktop-updater: {} {failure}", self.check_failed_message());
                self.state = self.state.on_check_failure(&self.check_failed_message(), checked_at, None);
            }
        }
    }

    /// A refresh before a download or install: a failure keeps the earlier offer.
    pub fn finish_refresh(&mut self, outcome: CheckOutcome, checked_at: &str) {
        match outcome {
            Ok((info, available)) => self.apply_found(info, available, checked_at),
            Err(failure) => eprintln!("desktop-updater: {} {failure}", self.check_failed_message()),
        }
    }

    fn apply_found(&mut self, info: UpdateInfo, available: bool, checked_at: &str) {
        let version = info.version.clone();
        self.offer = Some(info);
        if !available || !self.offerable(&version) {
            self.state = self.no_offer_state(checked_at);
            return;
        }
        if self.state.is_offered() && self.state.available_version.as_deref() == Some(version.as_str()) {
            return;
        }
        self.state = self.state.on_update_available(&version, checked_at);
    }

    pub fn admit_download(&mut self) -> Admission {
        if !self.configured || self.state.status != Status::Available {
            return Admission::Refused;
        }
        match self.active {
            Some(Action::Check) => Admission::WaitForCheck,
            Some(_) => Admission::Refused,
            None => {
                self.active = Some(Action::Download);
                Admission::Admitted
            }
        }
    }

    /// After the refresh: the file to fetch, `None` when nothing is on offer any more.
    pub fn start_download(&mut self) -> Option<Result<(UpdateInfo, ResolvedFile, &'static str), Failure>> {
        if self.state.status != Status::Available {
            return None;
        }
        let picked = (|| {
            let info = self.offer.clone().ok_or_else(|| Failure::new("ERR_UPDATER_NO_FILES_PROVIDED", "Please check update first"))?;
            let base = self.env.feed.clone().ok_or_else(|| Failure::new("ERR_UPDATER_INVALID_UPDATE_INFO", "No feed"))?;
            let files = feed::resolve_files(&info, &base).map_err(|e| Failure::new("ERR_UPDATER_INVALID_UPDATE_INFO", e))?;
            let (file, extension) = self.env.pick(files)?;
            Ok((info, file, extension))
        })();
        self.state = self.state.on_download_start();
        Some(picked)
    }

    pub fn progress(&mut self, percent: f64) -> bool {
        if self.state.should_broadcast_progress(percent) || self.state.message.is_some() {
            self.state = self.state.on_download_progress(percent);
            return true;
        }
        false
    }

    /// The `update-downloaded` handler, or the download's failure.
    pub fn finish_download(&mut self, version: &str, result: Result<PathBuf, Failure>) -> bool {
        match result {
            Ok(path) => {
                // A download can finish after its track switch moved on; never offer that build.
                if !self.offerable(version) {
                    if self.state.status == Status::Downloading {
                        self.state = self.state.on_no_update(&now());
                    }
                    return false;
                }
                self.downloaded_file = Some(path);
                self.state = self.state.on_download_complete(version);
                true
            }
            Err(failure) => {
                let message = format!("Electron updater failed to download the update on channel {}. {failure}", self.state.channel);
                eprintln!("desktop-updater: {message}");
                self.state = self.state.on_download_failure(&message);
                false
            }
        }
    }

    pub fn finish_action(&mut self, action: Action) -> bool {
        if self.active == Some(action) {
            self.active = None;
            return true;
        }
        false
    }

    /// `downloadedFileMissing`: a cache cleaner can delete the download.
    pub fn downloaded_file_missing(&self) -> bool {
        self.downloaded_file.as_ref().is_some_and(|path| !path.exists())
    }

    pub fn admit_install(&mut self, expected: Option<&str>) -> Admission {
        let has_expected = self.state.downloaded_version.as_deref().is_some_and(|v| expected.is_none_or(|e| e == v));
        if self.quitting || !self.configured || !has_expected {
            return Admission::Refused;
        }
        match self.active {
            Some(Action::Check) => return Admission::WaitForCheck,
            Some(_) => return Admission::Refused,
            None => {}
        }
        let installable = self.state.status == Status::Downloaded
            || (self.state.status == Status::Error && matches!(self.state.error_context, None | Some(ErrorContext::Install)));
        if !installable {
            return Admission::Refused;
        }
        self.active = Some(Action::Install);
        Admission::Admitted
    }

    /// Queues the install for the quit; the install itself runs once the server has stopped.
    pub fn begin_install(&mut self) -> Result<(), String> {
        let (Some(file), Some(target)) = (self.downloaded_file.clone(), self.state.downloaded_version.clone()) else {
            let message = "Electron updater failed to quit and install the update on channel {channel} (silent: true, force run after: true).".replace("{channel}", &self.state.channel);
            self.state = self.state.on_install_failure(&message);
            self.finish_action(Action::Install);
            return Err(message);
        };
        self.quitting = true;
        install::schedule(install::Pending { kind: self.env.kind.clone(), file, runtime: self.env.runtime.clone() }, &self.env.app_version, &target);
        Ok(())
    }

    /// `setChannel` up to persisting: `Ok(true)` when nothing changes.
    pub fn begin_channel(&mut self, next: &str, minimum: Option<String>) -> Result<bool, String> {
        if let Some(active) = self.active {
            return Err(format!(
                "Cannot change the desktop update channel to {next} while an update {} action is in progress.",
                active.name()
            ));
        }
        self.active = Some(Action::Channel);
        let previous_floor = std::mem::replace(&mut self.floor, minimum);
        let retained = self.state.downloaded_version.clone().or_else(|| self.state.available_version.clone());
        // A build from another track re-checks, so retrying a track switch finds an older release.
        // So does a retained offer below the new floor, which must not install.
        if next == self.state.channel
            && next == channel_of(&self.env.app_version)
            && retained.as_deref().is_none_or(|v| self.offerable(v))
        {
            self.finish_action(Action::Channel);
            return Ok(true);
        }
        if (self.persist)(next).is_err() {
            self.floor = previous_floor;
            self.finish_action(Action::Channel);
            return Err(format!("Failed to persist the {next} desktop update channel."));
        }
        self.state = self.base_state(next, self.disabled_reason());
        Ok(false)
    }
}

/// electron-updater's `checkForUpdates` request: the channel file, and whether it names an update
/// for this build (`isUpdateAvailable`).
pub async fn run_check(
    http: reqwest::Client,
    target: Option<(Url, String)>,
    current: String,
    allow_downgrade: bool,
    os_release: Option<String>,
) -> CheckOutcome {
    let (base, file) = target.ok_or_else(|| Failure::new("ERR_UPDATER_INVALID_UPDATE_INFO", "No feed"))?;
    let info = download::fetch_info(&http, &base, &file).await?;
    let available = feed::is_update(&info, &current, allow_downgrade)?
        && os_release.as_deref().is_none_or(|os| feed::supported_on(info.minimum_system_version.as_deref(), os))
        && info.staging_percentage.as_ref().is_none_or(|p| feed::within_rollout(Some(p), &staging_id()));
    Ok((info, available))
}

pub type SpawnIo = Rc<dyn Fn(Pin<Box<dyn Future<Output = ()> + Send>>)>;

/// The updater the About pane and sidebar watch.
pub struct Updater {
    pub core: Core,
    http: reqwest::Client,
    spawn_io: SpawnIo,
    waiters: Vec<async_channel::Sender<()>>,
    _poller: Option<Task<()>>,
}

enum Fetched {
    Progress(f64),
    Done(Result<PathBuf, Failure>),
}

impl Updater {
    pub fn new(mut core: Core, spawn_io: SpawnIo, cx: &mut Context<Self>) -> Self {
        core.configure();
        let poller = core.configured.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(STARTUP_DELAY).await;
                loop {
                    let Ok(check) = this.update(cx, |this, cx| this.check_for_updates(true, false, cx)) else { return };
                    check.await;
                    cx.background_executor().timer(POLL_INTERVAL).await;
                }
            })
        });
        Self { core, http: download::http(), spawn_io, waiters: Vec::new(), _poller: poller }
    }

    pub fn state(&self) -> &State {
        &self.core.state
    }

    fn io<T: Send + 'static>(&self, future: impl Future<Output = T> + Send + 'static) -> async_channel::Receiver<T> {
        let (tx, rx) = async_channel::bounded(1);
        (self.spawn_io)(Box::pin(async move {
            let _ = tx.send(future.await).await;
        }));
        rx
    }

    fn fetch(&self, allow_downgrade: bool) -> async_channel::Receiver<CheckOutcome> {
        let env = &self.core.env;
        self.io(run_check(self.http.clone(), self.core.check_target(), env.app_version.clone(), allow_downgrade, env.os_release.clone()))
    }

    fn finish(&mut self, action: Action) {
        if self.core.finish_action(action) {
            for waiter in self.waiters.drain(..) {
                let _ = waiter.try_send(());
            }
        }
    }

    fn wait_for_action(&mut self) -> async_channel::Receiver<()> {
        let (tx, rx) = async_channel::bounded(1);
        self.waiters.push(tx);
        rx
    }

    /// `checkForUpdates`: `acquire` reserves the updater; a channel change already holds it.
    fn check_for_updates(&mut self, acquire: bool, allow_downgrade: bool, cx: &mut Context<Self>) -> Task<bool> {
        if self.core.begin_check(acquire, &now()).is_none() {
            return Task::ready(false);
        }
        cx.notify();
        let fetched = self.fetch(allow_downgrade);
        cx.spawn(async move |this, cx| {
            let outcome = fetched.recv().await.unwrap_or_else(|_| Err(Failure::new("ERR_UPDATER_CANCELLED", "cancelled")));
            let _ = this.update(cx, |this, cx| {
                this.core.finish_check(outcome, &now());
                if acquire {
                    this.finish(Action::Check);
                }
                cx.notify();
            });
            true
        })
    }

    /// `check`: whether a check ran, and the state after it.
    pub fn check(&mut self, allow_downgrade: bool, cx: &mut Context<Self>) -> Task<(bool, State)> {
        let check = self.check_for_updates(true, allow_downgrade, cx);
        cx.spawn(async move |this, cx| {
            let checked = check.await;
            let state = this.read_with(cx, |this, _| this.core.state.clone()).unwrap_or_else(|_| State::initial("", "", "", ""));
            (checked, state)
        })
    }

    fn result(&self, accepted: bool, completed: bool) -> super::logic::ActionResult {
        super::logic::ActionResult { accepted, completed, state: self.core.state.clone() }
    }

    async fn admit(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        admit: impl Fn(&mut Core) -> Admission,
    ) -> Option<bool> {
        loop {
            let admission = this.update(cx, |this, _| admit(&mut this.core)).ok()?;
            match admission {
                Admission::Admitted => return Some(true),
                Admission::Refused => return Some(false),
                Admission::WaitForCheck => {
                    let wait = this.update(cx, |this, _| this.wait_for_action()).ok()?;
                    let _ = wait.recv().await;
                }
            }
        }
    }

    /// `downloadAvailableUpdate`: `refresh` re-reads the feed first, since the last check can be
    /// hours old.
    pub fn download(&mut self, refresh: bool, cx: &mut Context<Self>) -> Task<super::logic::ActionResult> {
        cx.spawn(async move |this, cx| {
            let refused = |this: &WeakEntity<Self>, cx: &mut AsyncApp| {
                this.read_with(cx, |this, _| this.result(false, false)).unwrap_or_else(|_| super::logic::ActionResult {
                    accepted: false,
                    completed: false,
                    state: State::initial("", "", "", ""),
                })
            };
            if Self::admit(&this, cx, Core::admit_download).await != Some(true) {
                return refused(&this, cx);
            }
            if refresh {
                let fetched = this
                    .update(cx, |this, _| {
                        let off_track = this.core.state.channel != channel_of(&this.core.env.app_version);
                        this.fetch(off_track)
                    })
                    .ok();
                if let Some(fetched) = fetched {
                    let outcome = fetched.recv().await.unwrap_or_else(|_| Err(Failure::new("ERR_UPDATER_CANCELLED", "cancelled")));
                    let _ = this.update(cx, |this, cx| {
                        this.core.finish_refresh(outcome, &now());
                        cx.notify();
                    });
                }
            }
            let Ok(Some(start)) = this.update(cx, |this, cx| {
                let start = this.core.start_download();
                cx.notify();
                start
            }) else {
                let _ = this.update(cx, |this, _| this.finish(Action::Download));
                return this.read_with(cx, |this, _| this.result(true, false)).unwrap_or_else(|_| refused(&this, cx));
            };
            let (version, outcome) = match start {
                Err(failure) => (String::new(), Err(failure)),
                Ok((info, file, extension)) => {
                    let (tx, rx) = async_channel::unbounded();
                    let started = this.update(cx, |this, _| {
                        let http = this.http.clone();
                        let cache = this.core.env.cache.clone();
                        let progress = tx.clone();
                        this.io(async move {
                            let result = match cache {
                                Some(cache) => download::download(&http, &cache, &file, extension, |p| {
                                    let _ = progress.try_send(Fetched::Progress(p));
                                })
                                .await,
                                None => Err(Failure::new("ERR_UPDATER_DOWNLOAD_FAILED", "no cache folder")),
                            };
                            let _ = tx.send(Fetched::Done(result)).await;
                        })
                    });
                    let mut outcome = Err(Failure::new("ERR_UPDATER_CANCELLED", "cancelled"));
                    if started.is_ok() {
                        while let Ok(event) = rx.recv().await {
                            match event {
                                Fetched::Progress(percent) => {
                                    let _ = this.update(cx, |this, cx| {
                                        if this.core.progress(percent) {
                                            cx.notify();
                                        }
                                    });
                                }
                                Fetched::Done(result) => {
                                    outcome = result;
                                    break;
                                }
                            }
                        }
                    }
                    (info.version, outcome)
                }
            };
            this.update(cx, |this, cx| {
                let completed = match outcome {
                    Err(failure) if version.is_empty() => {
                        this.core.finish_download("", Err(failure));
                        false
                    }
                    outcome => this.core.finish_download(&version, outcome),
                };
                this.finish(Action::Download);
                cx.notify();
                this.result(true, completed)
            })
            .unwrap_or_else(|_| refused(&this, cx))
        })
    }

    /// `installWithExpectedVersion`: a lost download is fetched again, and a newer release
    /// published since the download replaces it, before the app quits to install.
    pub fn install(&mut self, expected: Option<String>, cx: &mut Context<Self>) -> Task<super::logic::ActionResult> {
        cx.spawn(async move |this, cx| {
            let snapshot = |this: &WeakEntity<Self>, cx: &mut AsyncApp, accepted: bool| {
                this.read_with(cx, |this, _| this.result(accepted, false)).unwrap_or_else(|_| super::logic::ActionResult {
                    accepted,
                    completed: false,
                    state: State::initial("", "", "", ""),
                })
            };
            let Ok((quitting, retained, missing)) = this.read_with(cx, |this, _| {
                (this.core.quitting, this.core.state.clone(), this.core.downloaded_file_missing())
            }) else {
                return snapshot(&this, cx, false);
            };
            if quitting {
                return snapshot(&this, cx, false);
            }
            let mut expected = expected;
            let retains = retained.downloaded_version.as_deref().is_some_and(|v| expected.as_deref().is_none_or(|e| e == v));
            let off_track = retained.channel != channel_of(&retained.current_version);
            if retains && missing {
                let _ = this.update(cx, |this, cx| {
                    this.core.state = this.core.state.on_download_lost();
                    cx.notify();
                });
                let Ok(download) = this.update(cx, |this, cx| this.download(true, cx)) else {
                    return snapshot(&this, cx, false);
                };
                let download = download.await;
                if !download.completed {
                    return super::logic::ActionResult { completed: false, ..download };
                }
                if expected.is_some() {
                    expected = download.state.downloaded_version.clone().or(expected);
                }
            } else if retains {
                let Ok(check) = this.update(cx, |this, cx| this.check_for_updates(true, off_track, cx)) else {
                    return snapshot(&this, cx, false);
                };
                let checked = check.await;
                let refreshed = this.read_with(cx, |this, _| this.core.state.clone()).ok();
                if let Some(refreshed) = refreshed.filter(|s| checked && s.status == Status::Available) {
                    let newer = refreshed.available_version.as_deref().zip(retained.downloaded_version.as_deref()).is_some_and(|(found, kept)| semver::compare(found, kept) == Ordering::Greater);
                    if !newer {
                        let _ = this.update(cx, |this, cx| {
                            this.core.state = retained.clone();
                            cx.notify();
                        });
                    } else {
                        let Ok(download) = this.update(cx, |this, cx| this.download(false, cx)) else {
                            return snapshot(&this, cx, false);
                        };
                        let download = download.await;
                        if !download.completed {
                            return super::logic::ActionResult { completed: false, ..download };
                        }
                        if expected.is_some() {
                            expected = download.state.downloaded_version.clone().or(expected);
                        }
                    }
                }
            }
            let expected_ref = expected.clone();
            if Self::admit(&this, cx, move |core| core.admit_install(expected_ref.as_deref())).await != Some(true) {
                return snapshot(&this, cx, false);
            }
            let queued = this.update(cx, |this, cx| {
                let queued = this.core.begin_install();
                cx.notify();
                queued
            });
            if matches!(queued, Ok(Ok(()))) {
                cx.update(|cx| cx.dispatch_action(&crate::Quit));
            }
            snapshot(&this, cx, true)
        })
    }

    /// `setChannel`: saves the track, and re-checks when the build may need another release.
    pub fn set_channel(&mut self, next: String, minimum: Option<String>, cx: &mut Context<Self>) -> Task<Result<State, String>> {
        cx.spawn(async move |this, cx| {
            // A background check holds the updater only briefly, so wait it out instead of refusing.
            loop {
                let wait = this
                    .update(cx, |this, _| (this.core.active == Some(Action::Check)).then(|| this.wait_for_action()))
                    .map_err(|_| "The update track did not change.".to_owned())?;
                match wait {
                    Some(wait) => {
                        let _ = wait.recv().await;
                    }
                    None => break,
                }
            }
            let unchanged = this
                .update(cx, |this, cx| {
                    let result = this.core.begin_channel(&next, minimum);
                    cx.notify();
                    result
                })
                .map_err(|_| "The update track did not change.".to_owned())??;
            if !unchanged {
                let check = this.update(cx, |this, cx| {
                    let off_track = next != channel_of(&this.core.env.app_version);
                    this.check_for_updates(false, off_track, cx)
                });
                if let Ok(check) = check {
                    check.await;
                }
                let _ = this.update(cx, |this, _| this.finish(Action::Channel));
            }
            this.read_with(cx, |this, _| this.core.state.clone()).map_err(|_| "The update track did not change.".to_owned())
        })
    }
}

/// `getOrCreateStagingUserId`: a random id kept with the app's settings, which places this
/// install in a staged rollout.
fn staging_id() -> uuid::Uuid {
    let path = std::env::var_os("T3CODE_GPUI_PREFS_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::config_dir()?.join("t3code-gpui")))
        .map(|dir| dir.join(".updaterId"));
    if let Some(id) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|text| uuid::Uuid::parse_str(text.trim()).ok()) {
        return id;
    }
    let id = uuid::Uuid::new_v4();
    if let Some(path) = path {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, id.to_string());
    }
    id
}

/// The updater as the app shares it.
pub struct UpdaterGlobal(pub Entity<Updater>);

impl Global for UpdaterGlobal {}

/// Starts the updater on the client's runtime; with no feed it stays off and never wakes.
pub fn init(cx: &mut App) {
    let client = crate::state::Stores::get(cx).client.clone();
    let spawn_io: SpawnIo = Rc::new(move |future| {
        drop(client.spawn(future));
    });
    let saved = crate::exposure::Settings::load().update_channel;
    let updater = cx.new(|cx| Updater::new(Core::new(Env::current(), saved), spawn_io, cx));
    cx.set_global(UpdaterGlobal(updater));
}

pub fn global(cx: &App) -> Option<Entity<Updater>> {
    cx.try_global::<UpdaterGlobal>().map(|global| global.0.clone())
}
