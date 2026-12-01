//! Hyprland capture (`HyprlandSnapShot.ts`): a bundled helper installed only by explicit setup,
//! and the binding the user adds to their own config.

use super::capture::{Feedback, FeedbackOptions, Frame, WindowSnapshot};
use super::exec::{self, SharedExec};
use super::feedback::{BoundsJson, Effects, Options, StartEffects};
use super::kde::decode_capture;
use super::session::{self, CaptureError, Env, HYPRLAND_CAPTURE_ACTION, SetupRequired, TempDir};
use crate::snapshot::runtime::{self, Latch};
use crate::snapshot::state::{HelperState, HelperStatus};
use futures_lite::future::Boxed as BoxFuture;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const EXECUTABLE: &str = "t3-hyprland-snap-shot";
const REFUSAL: &str = "The capture helper must be a regular file, not a link.";

#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    pub bundle: PathBuf,
    pub data_home: PathBuf,
}

impl Paths {
    pub fn executable(&self) -> PathBuf {
        self.data_home.join("t3code").join("hyprland-capture").join(EXECUTABLE)
    }
}

fn binding(app_id: &str, lua: bool) -> Result<String, String> {
    if app_id.is_empty()
        || !app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return Err("Invalid capture application ID.".into());
    }
    let action = format!("{app_id}:{HYPRLAND_CAPTURE_ACTION}");
    Ok(if lua {
        format!("hl.bind(\"CTRL + SHIFT + 2\", hl.dsp.global(\"{action}\"))")
    } else {
        format!("bind = CTRL SHIFT, 2, global, {action}")
    })
}

/// `hyprlandCaptureShortcut`: the binding to add and the user-owned config to add it to
/// (Omarchy owns its defaults).
pub fn shortcut(app_id: &str, home: &Path, env: &Env) -> (String, PathBuf) {
    let config_home = env("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    shortcut_in(app_id, &config_home)
}

pub fn shortcut_in(app_id: &str, config_home: &Path) -> (String, PathBuf) {
    let directory = config_home.join("hypr");
    let exists = |name: &str| directory.join(name).exists();
    let lua = exists("hyprland.lua");
    let bindings = if lua { "bindings.lua" } else { "bindings.conf" };
    let config = if exists(bindings) {
        bindings
    } else if lua {
        "hyprland.lua"
    } else {
        "hyprland.conf"
    };
    (binding(app_id, lua).unwrap_or_default(), directory.join(config))
}

pub struct Hyprland {
    pub paths: Paths,
    exec: SharedExec,
    effects: Arc<dyn StartEffects>,
}

impl Hyprland {
    pub fn new(paths: Paths, exec: SharedExec, effects: Arc<dyn StartEffects>) -> Self {
        Hyprland {
            paths,
            exec,
            effects,
        }
    }

    pub fn system(paths: Paths) -> Self {
        Hyprland::new(paths, exec::system(), Arc::new(super::feedback::Native))
    }

    async fn run(&self, args: Vec<String>, cancel: Option<Latch<()>>) -> Result<String, String> {
        self.exec
            .run(self.paths.executable(), args, exec::HELPER, cancel)
            .await
            .map_err(|failure| {
                let stderr = failure.stderr.trim();
                if stderr.is_empty() {
                    "Hyprland capture did not respond. Check capture setup and try again.".into()
                } else {
                    stderr.to_owned()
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
        let Some(installed) = exec::regular_file(&self.paths.executable(), REFUSAL)? else {
            return Ok(HelperState::new(
                HelperStatus::NotInstalled,
                "Install the bundled helper to capture the window you're using.",
            ));
        };
        let Some(bundle) = exec::regular_file(&self.paths.bundle, REFUSAL)? else {
            return Err(
                "The Hyprland capture helper is missing from this build. Update or reinstall T3 Code."
                    .into(),
            );
        };
        if installed != bundle {
            return Ok(HelperState::new(
                HelperStatus::UpdateRequired,
                "Update the bundled capture helper to continue.",
            ));
        }
        let capabilities = self.run(vec!["check".into()], None).await?;
        let feedback = serde_json::from_str::<serde_json::Value>(&capabilities)
            .ok()
            .and_then(|value| value.get("feedbackAvailable").and_then(serde_json::Value::as_bool))
            .ok_or_else(|| "Couldn't check Hyprland capture access.".to_owned())?;
        Ok(HelperState {
            status: HelperStatus::Ready,
            message: "Helper ready. Hyprland may ask for screen-sharing permission on your first capture."
                .into(),
            feedback_available: Some(feedback),
        })
    }

    pub fn perform(&self, remove: bool) -> Result<(), String> {
        let executable = self.paths.executable();
        let directory = executable.parent().unwrap_or(Path::new("/"));
        exec::regular_dir(directory, "The capture helper directory must not be a link.")?;
        exec::regular_file(&executable, REFUSAL)?;
        if remove {
            return match std::fs::remove_file(&executable) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
                _ => Ok(()),
            };
        }
        let Some(bundle) = exec::regular_file(&self.paths.bundle, REFUSAL)? else {
            return Err("The Hyprland capture helper is missing from this build.".into());
        };
        exec::install_file(&executable, &bundle, 0o755)
    }

    pub async fn capture(self: &Arc<Self>, options: Option<FeedbackOptions>) -> Result<WindowSnapshot, CaptureError> {
        let mut state = self.state().await;
        if state.status == HelperStatus::UpdateRequired {
            if self.perform(false).is_err() {
                return Err(CaptureError::SetupRequired(SetupRequired(state.message)));
            }
            state = self.state().await;
        }
        if state.status != HelperStatus::Ready {
            return Err(CaptureError::SetupRequired(SetupRequired(state.message)));
        }
        let directory =
            TempDir::new("t3-hyprland-capture-").map_err(|e| CaptureError::failed(e.to_string()))?;
        let output = self
            .run(vec!["capture".into(), directory.path.to_string_lossy().into_owned()], None)
            .await
            .map_err(CaptureError::Failed)?;
        let window = decode_capture(&output, true).map_err(CaptureError::Failed)?;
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
                        self.paths.executable(),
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
                hyprland: self.clone(),
                effects,
                target: Mutex::default(),
                cancel: Latch::default(),
            })),
        })
    }
}

struct HelperFeedback {
    hyprland: Arc<Hyprland>,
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
        let (hyprland, cancel) = (self.hyprland.clone(), self.cancel.clone());
        Box::pin(async move {
            hyprland
                .run(vec!["activate".into(), std::process::id().to_string(), title], Some(cancel))
                .await
                .map(|_| ())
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

    const WINDOW: &str = r#"{"title":"Notes","appName":"editor","appIdentifier":"editor","processId":123,"bounds":{"x":-1920,"y":20,"width":800,"height":600},"clientBounds":{"x":-1920,"y":20,"width":800,"height":600}}"#;

    struct Fixture {
        _dir: TempDir,
        paths: Paths,
        exec: Arc<Scripted>,
        denial: Arc<AtomicBool>,
        metadata: Arc<Mutex<&'static str>>,
        started: Arc<AtomicBool>,
    }

    struct NoEffects(Arc<AtomicBool>);

    impl StartEffects for NoEffects {
        fn start(&self, _: PathBuf, _: PathBuf, _: Options) -> BoxFuture<Option<Arc<dyn Effects>>> {
            self.0.store(true, Ordering::SeqCst);
            Box::pin(async { None })
        }
    }

    fn fixture() -> Fixture {
        let dir = TempDir::new("t3-hypr-test-").unwrap();
        let paths = Paths {
            bundle: dir.path.join("bundle"),
            data_home: dir.path.join("user data"),
        };
        std::fs::write(&paths.bundle, "bundled executable").unwrap();
        let denial = Arc::new(AtomicBool::new(false));
        let metadata = Arc::new(Mutex::new(WINDOW));
        let exec = {
            let (denial, metadata) = (denial.clone(), metadata.clone());
            let png = png(2, 1);
            Scripted::new(move |_, args| match args.first().map(String::as_str) {
                Some("capture") if denial.load(Ordering::SeqCst) => {
                    Err(failed("Check screen-sharing permission."))
                }
                Some("capture") => {
                    std::fs::write(Path::new(&args[1]).join("capture.png"), &png).unwrap();
                    Ok(format!(r#"{{"window":{}}}"#, metadata.lock().unwrap()))
                }
                _ => Ok(r#"{"feedbackAvailable":true}"#.into()),
            })
        };
        Fixture {
            _dir: dir,
            paths,
            exec,
            denial,
            metadata,
            started: Arc::new(AtomicBool::new(false)),
        }
    }

    fn hyprland(f: &Fixture) -> Arc<Hyprland> {
        Arc::new(Hyprland::new(f.paths.clone(), f.exec.clone(), Arc::new(NoEffects(f.started.clone()))))
    }

    #[test]
    fn installs_offline_and_probes_only_capabilities() {
        let f = fixture();
        let hyprland = hyprland(&f);
        hyprland.perform(false).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(f.paths.executable()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        let state = block_on(hyprland.state());
        assert_eq!((state.status, state.feedback_available), (HelperStatus::Ready, Some(true)));
        assert_eq!(
            *f.exec.calls.lock().unwrap(),
            vec![(f.paths.executable(), vec!["check".to_owned()])]
        );
    }

    #[test]
    fn updates_explicitly_and_removes_only_its_helper() {
        let f = fixture();
        let hyprland = hyprland(&f);
        hyprland.perform(false).unwrap();
        let unrelated = f.paths.data_home.join("keep.txt");
        std::fs::write(&unrelated, "keep").unwrap();
        std::fs::write(&f.paths.bundle, "update").unwrap();
        assert_eq!(block_on(hyprland.state()).status, HelperStatus::UpdateRequired);
        hyprland.perform(false).unwrap();
        assert_eq!(block_on(hyprland.state()).status, HelperStatus::Ready);
        hyprland.perform(true).unwrap();
        assert_eq!(block_on(hyprland.state()).status, HelperStatus::NotInstalled);
        assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "keep");
    }

    #[test]
    fn updates_a_stale_helper_before_capturing() {
        let f = fixture();
        let hyprland = hyprland(&f);
        hyprland.perform(false).unwrap();
        std::fs::write(&f.paths.bundle, "update").unwrap();
        let result = block_on(hyprland.capture(None)).unwrap();
        assert_eq!(result.png, png(2, 1));
        assert_eq!(std::fs::read_to_string(f.paths.executable()).unwrap(), "update");
    }

    #[test]
    fn leaves_first_installation_to_setup() {
        let f = fixture();
        let error = block_on(hyprland(&f).capture(None)).err().unwrap();
        assert!(matches!(error, CaptureError::SetupRequired(_)));
        assert!(!f.paths.executable().exists());
    }

    #[test]
    fn does_not_overwrite_a_linked_executable() {
        let f = fixture();
        let executable = f.paths.executable();
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&f.paths.bundle, &executable).unwrap();
        assert!(hyprland(&f).perform(false).unwrap_err().contains("not a link"));
        assert_eq!(std::fs::read_to_string(&f.paths.bundle).unwrap(), "bundled executable");
    }

    #[test]
    fn uses_the_active_config_syntax_and_user_bindings() {
        for lua in [true, false] {
            let dir = TempDir::new("t3-hypr-config-").unwrap();
            let config = dir.path.join("hypr");
            std::fs::create_dir(&config).unwrap();
            std::fs::write(config.join(if lua { "hyprland.lua" } else { "hyprland.conf" }), "custom config").unwrap();
            std::fs::write(config.join(if lua { "bindings.lua" } else { "bindings.conf" }), "custom bindings").unwrap();
            let (binding, path) = shortcut_in("com.t3tools.T3Code", &dir.path);
            assert_eq!(path, config.join(if lua { "bindings.lua" } else { "bindings.conf" }));
            assert_eq!(
                binding,
                if lua {
                    r#"hl.bind("CTRL + SHIFT + 2", hl.dsp.global("com.t3tools.T3Code:capture-window"))"#
                } else {
                    "bind = CTRL SHIFT, 2, global, com.t3tools.T3Code:capture-window"
                }
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "custom bindings");
        }
    }

    #[test]
    fn captures_exact_window_metadata_and_focuses_through_the_helper() {
        let f = fixture();
        let hyprland = hyprland(&f);
        hyprland.perform(false).unwrap();
        let result = block_on(hyprland.capture(None)).unwrap();
        let window = result.window.unwrap();
        assert_eq!((window.title.as_str(), window.bounds.x), ("Notes", -1920));
        block_on(result.feedback.as_ref().unwrap().activate("T3 destination".into())).unwrap();
        let (executable, args) = f.exec.ran("activate").unwrap();
        assert_eq!(executable, f.paths.executable());
        assert_eq!(args, vec!["activate".to_owned(), std::process::id().to_string(), "T3 destination".into()]);
        let (_, capture) = f.exec.ran("capture").unwrap();
        assert!(!Path::new(&capture[1]).exists());
    }

    #[test]
    fn does_not_guess_metadata_when_the_window_changed() {
        let f = fixture();
        let hyprland = hyprland(&f);
        hyprland.perform(false).unwrap();
        *f.metadata.lock().unwrap() = "null";
        let result = block_on(hyprland.capture(Some(FeedbackOptions { flash: true, animate: true }))).unwrap();
        assert!(result.window.is_none());
        assert!(!f.started.load(Ordering::SeqCst));
    }

    #[test]
    fn surfaces_a_denial_without_a_picker_and_removes_output() {
        let f = fixture();
        let hyprland = hyprland(&f);
        hyprland.perform(false).unwrap();
        f.denial.store(true, Ordering::SeqCst);
        let error = block_on(hyprland.capture(None)).err().unwrap();
        assert!(error.message().contains("screen-sharing permission"));
        let (_, capture) = f.exec.ran("capture").unwrap();
        assert!(!Path::new(&capture[1]).exists());
    }

    #[test]
    fn keeps_capture_working_when_an_overlay_cannot_start() {
        let f = fixture();
        let hyprland = hyprland(&f);
        hyprland.perform(false).unwrap();
        let result = block_on(hyprland.capture(Some(FeedbackOptions { flash: true, animate: true }))).unwrap();
        assert_eq!(result.png, png(2, 1));
        assert!(f.started.load(Ordering::SeqCst));
        assert!(!result.feedback.unwrap().animation_started());
    }
}
