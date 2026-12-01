//! KDE Plasma capture (`KdeSnapShot.ts`): KWin authorizes a dedicated installed helper named by
//! a desktop entry, so setup installs both and refreshes KService.

use super::capture::{Feedback, FeedbackOptions, Frame, WindowMetadata, WindowSnapshot};
use super::exec::{self, Failure, SharedExec};
use super::feedback::{BoundsJson, Effects, Options, StartEffects};
use super::session::{self, CaptureError, SetupRequired, TempDir};
use crate::snapshot::runtime::{self, Latch};
use crate::snapshot::state::{HelperState, HelperStatus};
use futures_lite::future::Boxed as BoxFuture;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const EXECUTABLE: &str = "t3-kde-snap-shot";
const DESKTOP_FILE: &str = "com.t3tools.T3Code.KdeCapture.desktop";
const MARKER: &str = "X-T3Code-Capture-Helper=true";

#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    pub bundle: PathBuf,
    pub data_home: PathBuf,
}

impl Paths {
    pub fn installed(&self) -> (PathBuf, PathBuf) {
        (
            self.data_home.join("t3code").join("kde-capture").join(EXECUTABLE),
            self.data_home.join("applications").join(DESKTOP_FILE),
        )
    }
}

fn escape_desktop_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// `escapeDesktopEntryExecArgument`.
pub fn escape_exec_argument(value: &str) -> String {
    let quoted = value
        .replace('\\', "\\\\")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('"', "\\\"")
        .replace('%', "%%");
    escape_desktop_string(&format!("\"{quoted}\""))
}

fn desktop_entry(executable: &Path) -> String {
    [
        "[Desktop Entry]".to_owned(),
        "Type=Application".into(),
        "Name=T3 Code SnapShots".into(),
        "NoDisplay=true".into(),
        format!("Exec={} check", escape_exec_argument(&executable.to_string_lossy())),
        // KService reads this custom property as a KConfig list, not an XDG ';' list.
        "X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2".into(),
        MARKER.into(),
        String::new(),
    ]
    .join("\n")
}

const REFUSAL: &str =
    "Capture helper files must be regular files. Remove the conflicting link before trying again.";

pub struct Kde {
    pub paths: Paths,
    exec: SharedExec,
    effects: Arc<dyn StartEffects>,
}

impl Kde {
    pub fn new(paths: Paths, exec: SharedExec, effects: Arc<dyn StartEffects>) -> Self {
        Kde {
            paths,
            exec,
            effects,
        }
    }

    pub fn system(paths: Paths) -> Self {
        Kde::new(paths, exec::system(), Arc::new(super::feedback::Native))
    }

    async fn run(&self, executable: &Path, args: Vec<String>, cancel: Option<Latch<()>>) -> Result<String, String> {
        let kbuild = executable == Path::new("kbuildsycoca6");
        self.exec
            .run(executable.to_owned(), args, exec::HELPER, cancel)
            .await
            .map_err(|Failure { stderr, .. }| {
                if kbuild {
                    "KDE couldn't register the capture helper. Make sure KDE's service tools (kbuildsycoca6) are installed, then reinstall the helper.".into()
                } else if stderr.contains("NoAuthorized") {
                    "KDE hasn't granted capture access. Reinstall the capture helper in setup, then try again.".into()
                } else if stderr.trim().is_empty() {
                    "The KDE capture helper did not respond. Reopen capture setup and check access.".into()
                } else {
                    stderr.trim().to_owned()
                }
            })
    }

    pub async fn state(&self) -> HelperState {
        match self.check().await {
            Ok(state) => state,
            Err(message) => HelperState::new(HelperStatus::Error, message),
        }
    }

    async fn check(&self) -> Result<HelperState, String> {
        let (executable, desktop) = self.paths.installed();
        let installed = exec::regular_file(&executable, REFUSAL)?;
        let entry = exec::regular_file(&desktop, REFUSAL)?;
        let (Some(installed), Some(entry)) = (installed, entry) else {
            return Ok(HelperState::new(
                HelperStatus::NotInstalled,
                "Install the bundled helper to capture the window you're using without a picker.",
            ));
        };
        let Some(bundle) = exec::regular_file(&self.paths.bundle, REFUSAL)? else {
            return Ok(HelperState::new(
                HelperStatus::Error,
                "The capture helper is missing from this build. Update or reinstall T3 Code.",
            ));
        };
        if installed != bundle || entry != desktop_entry(&executable).as_bytes() {
            return Ok(HelperState::new(
                HelperStatus::UpdateRequired,
                "Update the bundled capture helper to continue.",
            ));
        }
        let capabilities = self.run(&executable, vec!["check".into()], None).await?;
        let capabilities: serde_json::Value =
            serde_json::from_str(&capabilities).map_err(|_| "Couldn't check KDE capture access.".to_owned())?;
        Ok(HelperState {
            status: HelperStatus::Ready,
            message: "KDE capture access is ready. Next, choose your shortcut.".into(),
            feedback_available: Some(
                capabilities
                    .get("feedbackAvailable")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
            ),
        })
    }

    pub async fn perform(&self, remove: bool) -> Result<(), String> {
        let (executable, desktop) = self.paths.installed();
        let entry = exec::regular_file(&desktop, REFUSAL)?;
        if let Some(entry) = &entry
            && !String::from_utf8_lossy(entry).split('\n').any(|line| line == MARKER)
        {
            return Err(
                "Another desktop entry uses the capture helper's name. Rename it before continuing."
                    .into(),
            );
        }
        let directory = executable.parent().unwrap_or(Path::new("/"));
        exec::regular_dir(directory, "The capture helper directory is not a regular directory.")?;
        exec::regular_file(&executable, REFUSAL)?;
        if remove {
            if entry.is_some() {
                std::fs::remove_file(&desktop).map_err(|e| e.to_string())?;
            }
            match std::fs::remove_file(&executable) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.to_string()),
                _ => {}
            }
        } else {
            let Some(bundle) = exec::regular_file(&self.paths.bundle, REFUSAL)? else {
                return Err(
                    "The capture helper is missing from this build. Update or reinstall T3 Code.".into(),
                );
            };
            exec::install_file(&executable, &bundle, 0o755)?;
            let parent = desktop.parent().unwrap_or(Path::new("/"));
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let staged = desktop.with_extension(format!("desktop.{}.tmp", uuid::Uuid::new_v4()));
            let written = (|| {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o644)
                    .open(&staged)
                    .map_err(|e| e.to_string())?;
                file.write_all(desktop_entry(&executable).as_bytes())
                    .map_err(|e| e.to_string())?;
                drop(file);
                std::fs::rename(&staged, &desktop).map_err(|e| e.to_string())
            })();
            let _ = std::fs::remove_file(&staged);
            written?;
        }
        // KService must see the new desktop entry before KWin checks the executable.
        self.run(Path::new("kbuildsycoca6"), vec!["--noincremental".into()], None)
            .await?;
        // AppImage search paths and locale affect KService caches; refresh in Plasma's session.
        let _ = self
            .run(
                Path::new("systemd-run"),
                [
                    "--user",
                    "--quiet",
                    "--wait",
                    "--collect",
                    "--pipe",
                    "--service-type=exec",
                    "kbuildsycoca6",
                    "--noincremental",
                ]
                .map(String::from)
                .to_vec(),
                None,
            )
            .await;
        Ok(())
    }

    pub async fn capture(self: &Arc<Self>, options: Option<FeedbackOptions>) -> Result<WindowSnapshot, CaptureError> {
        let state = self.state().await;
        if state.status != HelperStatus::Ready {
            return Err(CaptureError::SetupRequired(SetupRequired(state.message)));
        }
        let (executable, _) = self.paths.installed();
        let directory = TempDir::new("t3-kde-capture-").map_err(|e| CaptureError::failed(e.to_string()))?;
        let output = self
            .run(&executable, vec!["capture".into(), directory.path.to_string_lossy().into_owned()], None)
            .await
            .map_err(CaptureError::Failed)?;
        let window = decode_capture(&output, false).map_err(CaptureError::Failed)?;
        let image = directory.path.join("capture.png");
        let png = runtime::unblock(move || session::read_png_file(&image))
            .await
            .map_err(CaptureError::Failed)?;
        let effects = match (&window, options) {
            (Some(window), Some(options))
                if state.feedback_available == Some(true) && (options.flash || options.animate) =>
            {
                self.effects
                    .start(
                        executable.clone(),
                        directory.path.clone(),
                        Options {
                            bounds: BoundsJson::from(window.bounds),
                            pid: std::process::id(),
                            flash: options.flash,
                            animate: options.animate,
                        },
                    )
                    .await
            }
            _ => None,
        };
        match &effects {
            Some(effects) => {
                let path = directory.keep();
                let closed = effects.closed();
                runtime::detach(async move {
                    closed.wait().await;
                    let _ = std::fs::remove_dir_all(path);
                });
            }
            None => drop(directory),
        }
        Ok(WindowSnapshot {
            png,
            window,
            feedback: Some(Arc::new(HelperFeedback {
                kde: self.clone(),
                executable,
                effects,
                target: Mutex::default(),
                cancel: Latch::default(),
            })),
        })
    }
}

/// The helper's `{"window": …|null}`; `client_bounds` is required.
pub fn decode_capture(output: &str, positive_pid: bool) -> Result<Option<WindowMetadata>, String> {
    let value: serde_json::Value =
        serde_json::from_str(output).map_err(|_| "Invalid capture helper output.".to_owned())?;
    let window = value
        .get("window")
        .ok_or_else(|| "Invalid capture helper output.".to_owned())?;
    if window.is_null() {
        return Ok(None);
    }
    let window: WindowMetadata = serde_json::from_value(window.clone())
        .map_err(|_| "Invalid capture helper output.".to_owned())?;
    let client = window
        .client_bounds
        .ok_or_else(|| "Invalid capture helper output.".to_owned())?;
    if !window.bounds.valid() || !client.valid() || (positive_pid && window.process_id == 0) {
        return Err("Invalid capture helper output.".into());
    }
    Ok(Some(window))
}

struct HelperFeedback {
    kde: Arc<Kde>,
    executable: PathBuf,
    effects: Option<Arc<dyn Effects>>,
    target: Mutex<String>,
    cancel: Latch<()>,
}

impl Feedback for HelperFeedback {
    fn animation_started(&self) -> bool {
        self.effects.as_ref().is_some_and(|e| e.animation_started())
    }

    fn activate(&self, title: String) -> BoxFuture<Result<(), String>> {
        if let Ok(mut target) = self.target.lock() {
            target.clone_from(&title);
        }
        let (kde, executable, cancel) = (self.kde.clone(), self.executable.clone(), self.cancel.clone());
        Box::pin(async move {
            let activation = TempDir::new("t3-kde-activate-").map_err(|e| e.to_string())?;
            let args = vec![
                "activate".into(),
                activation.path.to_string_lossy().into_owned(),
                std::process::id().to_string(),
                title,
            ];
            kde.run(&executable, args, Some(cancel)).await.map(|_| ())
        })
    }

    fn animate_to(&self, frame: Frame) -> BoxFuture<Result<(), String>> {
        let effects = self.effects.clone();
        let title = self.target.lock().map(|t| t.clone()).unwrap_or_default();
        Box::pin(async move {
            if let Some(effects) = effects {
                effects.animate_to(title, frame).await;
            }
            Ok(())
        })
    }

    fn complete(&self) -> BoxFuture<()> {
        let (effects, cancel) = (self.effects.clone(), self.cancel.clone());
        Box::pin(async move {
            if let Some(effects) = effects {
                effects.complete().await;
            }
            cancel.set(());
        })
    }

    fn close(&self) {
        if let Some(effects) = &self.effects {
            effects.close();
        }
        self.cancel.set(());
    }
}

#[cfg(test)]
mod tests {
    use super::super::exec::tests::{Scripted, failed};
    use super::super::session::tests::png;
    use super::*;
    use crate::snapshot::runtime::block_on;
    use std::sync::atomic::{AtomicBool, Ordering};

    const WINDOW: &str = r#"{"window":{"title":"Document","appName":"Kate","appIdentifier":"org.kde.kate","processId":123,"bounds":{"x":20,"y":10,"width":800,"height":600},"clientBounds":{"x":20,"y":39,"width":800,"height":571}}}"#;

    struct Fixture {
        dir: TempDir,
        paths: Paths,
        exec: Arc<Scripted>,
        denial: Arc<AtomicBool>,
        effects: Arc<FakeEffects>,
    }

    #[derive(Default)]
    struct FakeEffects {
        result: Mutex<Option<Option<Arc<dyn Effects>>>>,
        started: AtomicBool,
    }

    impl StartEffects for FakeEffects {
        fn start(&self, _: PathBuf, _: PathBuf, _: Options) -> BoxFuture<Option<Arc<dyn Effects>>> {
            self.started.store(true, Ordering::SeqCst);
            let result = self.result.lock().unwrap().clone().flatten();
            Box::pin(async move { result })
        }
    }

    fn fixture() -> Fixture {
        let dir = TempDir::new("t3-kde-test-").unwrap();
        let paths = Paths {
            bundle: dir.path.join("bundled-helper"),
            data_home: dir.path.join("user data"),
        };
        std::fs::write(&paths.bundle, "bundled executable").unwrap();
        let denial = Arc::new(AtomicBool::new(false));
        let png = png(2, 1);
        let exec = {
            let denial = denial.clone();
            Scripted::new(move |executable, args| match args.first().map(String::as_str) {
                Some("capture") => {
                    std::fs::write(Path::new(&args[1]).join("capture.png"), &png).unwrap();
                    Ok(WINDOW.into())
                }
                Some("check") if denial.load(Ordering::SeqCst) => {
                    Err(failed("org.kde.KWin.ScreenShot2.Error.NoAuthorized"))
                }
                _ if executable == Path::new("kbuildsycoca6") => Ok(String::new()),
                _ => Ok(r#"{"ready":true,"feedbackAvailable":true}"#.into()),
            })
        };
        Fixture {
            dir,
            paths,
            exec,
            denial,
            effects: Arc::new(FakeEffects::default()),
        }
    }

    fn kde(f: &Fixture) -> Arc<Kde> {
        Arc::new(Kde::new(f.paths.clone(), f.exec.clone(), f.effects.clone()))
    }

    #[test]
    fn installed_files_are_not_kde_authorization_and_denial_has_no_picker() {
        let f = fixture();
        let kde = kde(&f);
        block_on(kde.perform(false)).unwrap();
        f.denial.store(true, Ordering::SeqCst);
        let state = block_on(kde.state());
        assert_eq!(state.status, HelperStatus::Error);
        assert!(state.message.contains("Reinstall"));
        let error = block_on(kde.capture(None)).err().unwrap();
        assert!(error.message().contains("Settings → SnapShots"));
        assert!(f.exec.ran("capture").is_none());
    }

    #[test]
    fn detects_an_update_updates_and_removes_only_its_registration() {
        let f = fixture();
        let kde = kde(&f);
        block_on(kde.perform(false)).unwrap();
        let unrelated = f.paths.data_home.join("applications").join("another-app.desktop");
        std::fs::write(&unrelated, "keep me").unwrap();
        std::fs::write(&f.paths.bundle, "updated helper").unwrap();
        assert_eq!(block_on(kde.state()).status, HelperStatus::UpdateRequired);
        block_on(kde.perform(false)).unwrap();
        assert_eq!(block_on(kde.state()).status, HelperStatus::Ready);
        block_on(kde.perform(true)).unwrap();
        assert_eq!(block_on(kde.state()).status, HelperStatus::NotInstalled);
        assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "keep me");
    }

    #[test]
    fn repairs_the_old_semicolon_permission_entry() {
        let f = fixture();
        let kde = kde(&f);
        block_on(kde.perform(false)).unwrap();
        let (_, desktop) = f.paths.installed();
        let permission = "X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2";
        let installed = std::fs::read_to_string(&desktop).unwrap();
        assert!(installed.split('\n').any(|line| line == permission));
        std::fs::write(&desktop, installed.replace(&format!("{permission}\n"), &format!("{permission};\n"))).unwrap();
        f.exec.calls.lock().unwrap().clear();
        assert_eq!(block_on(kde.state()).status, HelperStatus::UpdateRequired);
        assert!(f.exec.calls.lock().unwrap().is_empty());
        block_on(kde.perform(false)).unwrap();
        assert_eq!(block_on(kde.state()).status, HelperStatus::Ready);
        let entries: Vec<_> = std::fs::read_dir(desktop.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![desktop.file_name().unwrap().to_owned()]);
    }

    #[test]
    fn verifies_access_without_a_systemd_user_manager() {
        let f = fixture();
        let kde = kde(&f);
        let png = png(2, 1);
        let denial = f.denial.clone();
        f.exec.set(move |executable, args| {
            if executable == Path::new("systemd-run") {
                return Err(Failure { missing: true, ..Failure::default() });
            }
            match args.first().map(String::as_str) {
                Some("capture") => {
                    std::fs::write(Path::new(&args[1]).join("capture.png"), &png).unwrap();
                    Ok(WINDOW.into())
                }
                Some("check") if denial.load(Ordering::SeqCst) => Err(failed("NoAuthorized")),
                _ => Ok(r#"{"feedbackAvailable":true}"#.into()),
            }
        });
        block_on(kde.perform(false)).unwrap();
        assert_eq!(block_on(kde.state()).status, HelperStatus::Ready);
        f.denial.store(true, Ordering::SeqCst);
        assert_eq!(block_on(kde.state()).status, HelperStatus::Error);
    }

    #[test]
    fn an_unrefreshed_registry_is_not_a_successful_install() {
        let f = fixture();
        f.exec.set(|_, _| Err(failed("Failed to rebuild registry")));
        let error = block_on(kde(&f).perform(false)).unwrap_err();
        assert!(error.contains("KDE couldn't register"));
    }

    #[test]
    fn refuses_links_and_unrelated_desktop_entries() {
        let f = fixture();
        let kde = kde(&f);
        let (executable, desktop) = f.paths.installed();
        std::fs::create_dir_all(desktop.parent().unwrap()).unwrap();
        std::fs::write(&desktop, "[Desktop Entry]\nName=Unrelated").unwrap();
        assert!(block_on(kde.perform(false)).unwrap_err().contains("Another desktop entry"));
        std::fs::remove_file(&desktop).unwrap();
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&f.paths.bundle, &executable).unwrap();
        assert!(block_on(kde.perform(false)).unwrap_err().contains("regular files"));
        assert_eq!(std::fs::read_to_string(&f.paths.bundle).unwrap(), "bundled executable");
    }

    #[test]
    fn captures_with_verified_identity_and_activates_only_the_owning_pid_and_title() {
        let f = fixture();
        let kde = kde(&f);
        block_on(kde.perform(false)).unwrap();
        let capture = block_on(kde.capture(None)).unwrap();
        assert_eq!(capture.png, png(2, 1));
        let window = capture.window.unwrap();
        assert_eq!((window.title.as_str(), window.process_id), ("Document", 123));
        assert_eq!(window.client_bounds.map(|b| b.y), Some(39));
        let feedback = capture.feedback.unwrap();
        assert!(!feedback.animation_started());
        let (_, args) = f.exec.ran("capture").unwrap();
        assert!(!Path::new(&args[1]).exists());
        block_on(feedback.activate("My \"Draft\"".into())).unwrap();
        let (_, activation) = f.exec.ran("activate").unwrap();
        assert_eq!(activation[2..], [std::process::id().to_string(), "My \"Draft\"".into()]);
        assert!(!Path::new(&activation[1]).exists());
        feedback.close();
        drop(f.dir);
    }

    struct Recorded {
        closed: Latch<()>,
        frames: Mutex<Vec<(String, Frame)>>,
    }

    impl Effects for Recorded {
        fn animation_started(&self) -> bool {
            true
        }
        fn closed(&self) -> Latch<()> {
            self.closed.clone()
        }
        fn animate_to(&self, title: String, frame: Frame) -> BoxFuture<()> {
            self.frames.lock().unwrap().push((title, frame));
            Box::pin(async {})
        }
        fn complete(&self) -> BoxFuture<()> {
            self.closed.set(());
            Box::pin(async {})
        }
        fn close(&self) {
            self.closed.set(());
        }
    }

    #[test]
    fn keeps_the_frozen_screenshot_until_landing_is_acknowledged() {
        let f = fixture();
        let kde = kde(&f);
        block_on(kde.perform(false)).unwrap();
        let recorded = Arc::new(Recorded {
            closed: Latch::default(),
            frames: Mutex::default(),
        });
        *f.effects.result.lock().unwrap() = Some(Some(recorded.clone() as Arc<dyn Effects>));
        let capture = block_on(kde.capture(Some(FeedbackOptions { flash: true, animate: true }))).unwrap();
        let (_, args) = f.exec.ran("capture").unwrap();
        let frozen = Path::new(&args[1]).join("capture.png");
        assert_eq!(std::fs::read(&frozen).unwrap(), png(2, 1));
        let feedback = capture.feedback.unwrap();
        assert!(feedback.animation_started());
        block_on(feedback.activate("Draft".into())).unwrap();
        let frame = Frame { x: 0.2, y: 0.5, width: 0.1, height: 0.2 };
        block_on(feedback.animate_to(frame)).unwrap();
        assert_eq!(*recorded.frames.lock().unwrap(), vec![("Draft".to_owned(), frame)]);
        block_on(feedback.complete());
        for _ in 0..200 {
            if !frozen.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!Path::new(&args[1]).exists());
    }

    #[test]
    fn keeps_the_image_when_optional_effects_fail() {
        let f = fixture();
        let kde = kde(&f);
        block_on(kde.perform(false)).unwrap();
        *f.effects.result.lock().unwrap() = Some(None);
        let capture = block_on(kde.capture(Some(FeedbackOptions { flash: true, animate: true }))).unwrap();
        assert_eq!(capture.png, png(2, 1));
        assert!(!capture.feedback.unwrap().animation_started());
        let (_, args) = f.exec.ran("capture").unwrap();
        assert!(!Path::new(&args[1]).exists());
    }

    #[test]
    fn escapes_exec_arguments_for_desktop_entries() {
        assert_eq!(escape_exec_argument("/a b/$x\"%"), r#""/a b/\\$x\\"%%""#);
    }
}
