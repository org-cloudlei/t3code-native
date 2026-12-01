//! The per-user T3 Code SnapShots GNOME extension (`GnomeCaptureSetup.ts`): installed from the
//! bundle with no download, enabled through GNOME Shell, and revocable in GNOME Extensions.

use super::dbus::{self, Arg, BusError, Call, SharedBus};
use crate::snapshot::runtime;
use crate::snapshot::state::{ExtensionState, ExtensionStatus};
use std::path::{Path, PathBuf};
use std::time::Duration;

const SHELL: &str = "org.gnome.Shell";
const SHELL_PATH: &str = "/org/gnome/Shell";
const EXTENSIONS: &str = "org.gnome.Shell.Extensions";
pub const UUID: &str = "snap-shot@t3.codes";
/// `gnome-extension/bundle.json`.
pub const FILES: [&str; 5] = [
    "metadata.json",
    "extension.js",
    "captureService.js",
    "captureFeedback.js",
    "feedbackGeometry.js",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    pub bundle: PathBuf,
    pub data_home: PathBuf,
}

#[derive(Debug, PartialEq, serde::Deserialize)]
struct Metadata {
    uuid: String,
    version: f64,
    #[serde(rename = "shell-version")]
    shell_version: Vec<String>,
}

fn metadata(path: &Path) -> Result<Metadata, std::io::Error> {
    let text = std::fs::read_to_string(path)?;
    let metadata: Metadata =
        serde_json::from_str(&text).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if metadata.uuid != UUID {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Unexpected extension."));
    }
    Ok(metadata)
}

fn installed(data_home: &Path) -> PathBuf {
    data_home.join("gnome-shell").join("extensions").join(UUID)
}

/// `installGnomeCaptureBundle`: stages the bundled files, keeps the replaced copy as a backup,
/// and refuses links or a downgrade.
pub fn install_bundle(paths: &Paths) -> Result<(), String> {
    let bundled = metadata(&paths.bundle.join("metadata.json")).map_err(|e| e.to_string())?;
    let parent = paths.data_home.join("gnome-shell").join("extensions");
    let target = installed(&paths.data_home);
    std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let existing = match std::fs::symlink_metadata(&target) {
        Ok(meta) if !meta.file_type().is_dir() => {
            return Err("The extension installation is not a regular directory. Manage it in GNOME Extensions instead.".into());
        }
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.to_string()),
    };
    if existing {
        let current = metadata(&target.join("metadata.json")).map_err(|e| e.to_string())?;
        if current.version > bundled.version {
            return Err("A newer extension is installed. Update T3 Code instead of replacing it.".into());
        }
    }
    let staged = parent.join(format!(".t3-capture-install-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&staged).map_err(|e| e.to_string())?;
    let result = (|| {
        use std::os::unix::fs::PermissionsExt;
        for name in FILES {
            std::fs::copy(paths.bundle.join(name), staged.join(name)).map_err(|e| e.to_string())?;
            std::fs::set_permissions(staged.join(name), std::fs::Permissions::from_mode(0o644))
                .map_err(|e| e.to_string())?;
        }
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        let mut backup = None;
        if existing {
            let backups = paths.data_home.join("t3code").join("extension-backups");
            std::fs::create_dir_all(&backups).map_err(|e| e.to_string())?;
            let slot = backups.join(format!("capture-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir(&slot).map_err(|e| e.to_string())?;
            let moved = slot.join(UUID);
            std::fs::rename(&target, &moved).map_err(|e| e.to_string())?;
            backup = Some(moved);
        }
        if let Err(error) = std::fs::rename(&staged, &target) {
            if let Some(backup) = backup {
                let _ = std::fs::rename(backup, &target);
            }
            return Err(error.to_string());
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&staged);
    result
}

pub struct Setup {
    paths: Paths,
    bus: SharedBus,
}

impl Setup {
    pub fn new(paths: Paths, bus: SharedBus) -> Self {
        Setup { paths, bus }
    }

    pub fn close(&self) {
        self.bus.disconnect();
    }

    async fn call(&self, interface: &str, member: &str, body: Vec<Arg>) -> Result<Arg, String> {
        let closed = self.bus.closed();
        if let Some(error) = closed.get() {
            return Err(error.message);
        }
        let reply = self.bus.call(Call::new(SHELL, SHELL_PATH, interface, member, body));
        let raced = futures_lite::future::or(reply, async move { Err(closed.wait().await) });
        let reply = runtime::timeout(Duration::from_secs(5), raced)
            .await
            .unwrap_or_else(|| Err(BusError::new("GNOME did not respond. Sign in to a GNOME Wayland session and try again.")))
            .map_err(|e| e.message)?;
        reply
            .body
            .into_iter()
            .next()
            .ok_or_else(|| "GNOME returned no setup information.".into())
    }

    pub async fn state(&self) -> ExtensionState {
        match self.check().await {
            Ok(state) => state,
            Err(message) => ExtensionState {
                status: ExtensionStatus::Error,
                message,
            },
        }
    }

    async fn check(&self) -> Result<ExtensionState, String> {
        let invalid = || "Could not check GNOME extension setup.".to_owned();
        let properties = self
            .call(dbus::PROPERTIES, "GetAll", vec![Arg::str(EXTENSIONS)])
            .await?;
        let info = self
            .call(EXTENSIONS, "GetExtensionInfo", vec![Arg::str(UUID)])
            .await?;
        let bundled = metadata(&self.paths.bundle.join("metadata.json")).map_err(|e| e.to_string())?;
        let current = match metadata(&installed(&self.paths.data_home).join("metadata.json")) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.to_string()),
        };
        let shell = properties.get("ShellVersion").and_then(Arg::as_str).ok_or_else(invalid)?;
        let user_extensions = properties
            .get("UserExtensionsEnabled")
            .and_then(Arg::as_bool)
            .ok_or_else(invalid)?;
        let number = |key: &str| info.get(key).and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|n| n as f64)));
        let state = number("state");
        let version = number("version");
        let error = info.get("error").and_then(Arg::as_str).unwrap_or("").to_owned();
        let major = shell.split('.').next().unwrap_or("");
        let make = |status, message: String| Ok(ExtensionState { status, message });
        if !bundled.shell_version.iter().any(|v| v == major) {
            return make(
                ExtensionStatus::Unsupported,
                format!(
                    "The bundled extension supports GNOME {}. This session runs GNOME {major}.",
                    bundled.shell_version.join(", ")
                ),
            );
        }
        if state.is_none() && current.is_none() {
            return make(
                ExtensionStatus::NotInstalled,
                "Install the bundled extension to capture the active window without a picker. No download or administrator password is needed.".into(),
            );
        }
        if let Some(current) = &current
            && (state.is_none() || version.is_some_and(|v| current.version > v))
        {
            return make(
                ExtensionStatus::RestartRequired,
                "Installed. Save your work, sign out of GNOME and sign back in, then return here to enable the extension. Restarting T3 Code alone is not enough.".into(),
            );
        }
        if current.as_ref().map(|c| c.version).or(version).unwrap_or(0.) < bundled.version {
            return make(
                ExtensionStatus::UpdateRequired,
                "A newer extension is bundled with this app. Install it, then sign out and back in to load the update.".into(),
            );
        }
        if !user_extensions {
            return make(
                ExtensionStatus::ExtensionsDisabled,
                "GNOME has disabled user extensions. Turn on Extensions in the GNOME Extensions app, then check again. T3 Code will not enable your other extensions for you.".into(),
            );
        }
        match state {
            Some(1.) => make(
                ExtensionStatus::Enabled,
                "The T3 Code extension is running. Active-window snapshots are available.".into(),
            ),
            Some(3. | 4.) => make(
                ExtensionStatus::Error,
                if error.is_empty() {
                    "GNOME could not load the extension. Check GNOME Extensions for details, or sign out and back in.".into()
                } else {
                    error
                },
            ),
            _ => make(
                ExtensionStatus::Disabled,
                "Enable the T3 Code extension to allow active-window snapshots. You can disable it here at any time.".into(),
            ),
        }
    }

    pub async fn perform(&self, action: GnomeAction) -> Result<(), String> {
        let state = self.state().await;
        if action == GnomeAction::Install {
            if !matches!(state.status, ExtensionStatus::NotInstalled | ExtensionStatus::UpdateRequired) {
                return Err(state.message);
            }
            // GNOME discovers a newly installed local extension at the next login.
            let paths = self.paths.clone();
            return runtime::unblock(move || install_bundle(&paths)).await;
        }
        if action == GnomeAction::Enable && state.status != ExtensionStatus::Disabled {
            return Err(state.message);
        }
        let member = if action == GnomeAction::Enable {
            "EnableExtension"
        } else {
            "DisableExtension"
        };
        let result = self.call(EXTENSIONS, member, vec![Arg::str(UUID)]).await?;
        if result.as_bool() != Some(true) {
            return Err("GNOME has not loaded the extension. Sign out and back in, then try again.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GnomeAction {
    Install,
    Enable,
    Disable,
}

#[cfg(test)]
mod tests {
    use super::super::fake::FakeBus;
    use super::super::session::TempDir;
    use super::*;
    use crate::snapshot::runtime::block_on;
    use std::sync::Arc;

    fn bundle() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../desktop/gnome-extension")
    }

    #[derive(Clone, Default)]
    struct Shell {
        state: Option<f64>,
        version: Option<f64>,
        shell: Option<&'static str>,
        disabled: bool,
        rejected: bool,
    }

    fn setup(shell: Shell, data_home: &Path) -> (Setup, Arc<FakeBus>) {
        let bus = FakeBus::new(move |_, call| {
            Ok(vec![match call.member.as_str() {
                "GetAll" => dbus::dict(vec![
                    ("ShellVersion", Arg::str(shell.shell.unwrap_or("50.0"))),
                    ("UserExtensionsEnabled", Arg::Bool(!shell.disabled)),
                ]),
                "GetExtensionInfo" => {
                    let mut entries = vec![("error", Arg::str(""))];
                    if let Some(state) = shell.state {
                        entries.push(("state", Arg::F64(state)));
                    }
                    if let Some(version) = shell.version {
                        entries.push(("version", Arg::F64(version)));
                    }
                    dbus::dict(entries)
                }
                _ => Arg::Bool(!shell.rejected),
            }])
        });
        (
            Setup::new(
                Paths {
                    bundle: bundle(),
                    data_home: data_home.to_owned(),
                },
                bus.clone(),
            ),
            bus,
        )
    }

    fn paths(home: &TempDir) -> Paths {
        Paths {
            bundle: bundle(),
            data_home: home.path.clone(),
        }
    }

    #[test]
    fn installs_exactly_the_bundle_and_leaves_other_extensions_alone() {
        let home = TempDir::new("t3-gnome-setup-test-").unwrap();
        let other = home.path.join("gnome-shell/extensions/other@example");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("keep.txt"), "keep").unwrap();
        install_bundle(&paths(&home)).unwrap();
        let mut files: Vec<String> = std::fs::read_dir(installed(&home.path))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        let mut expected: Vec<String> = FILES.iter().map(|f| f.to_string()).collect();
        expected.sort();
        assert_eq!(files, expected);
        for file in FILES {
            assert_eq!(
                std::fs::read(installed(&home.path).join(file)).unwrap(),
                std::fs::read(bundle().join(file)).unwrap()
            );
        }
        assert_eq!(std::fs::read_to_string(other.join("keep.txt")).unwrap(), "keep");
    }

    #[test]
    fn keeps_the_replaced_extension_as_a_backup() {
        let home = TempDir::new("t3-gnome-setup-test-").unwrap();
        install_bundle(&paths(&home)).unwrap();
        std::fs::write(installed(&home.path).join("custom.txt"), "local change").unwrap();
        install_bundle(&paths(&home)).unwrap();
        let backups = home.path.join("t3code/extension-backups");
        let backup = std::fs::read_dir(&backups).unwrap().next().unwrap().unwrap().path();
        assert_eq!(std::fs::read_to_string(backup.join(UUID).join("custom.txt")).unwrap(), "local change");
    }

    #[test]
    fn an_incomplete_bundle_does_not_damage_the_installed_extension() {
        let home = TempDir::new("t3-gnome-setup-test-").unwrap();
        install_bundle(&paths(&home)).unwrap();
        let incomplete = home.path.join("incomplete");
        std::fs::create_dir(&incomplete).unwrap();
        std::fs::copy(bundle().join("metadata.json"), incomplete.join("metadata.json")).unwrap();
        assert!(install_bundle(&Paths {
            bundle: incomplete,
            data_home: home.path.clone(),
        })
        .is_err());
        assert_eq!(
            std::fs::read(installed(&home.path).join("extension.js")).unwrap(),
            std::fs::read(bundle().join("extension.js")).unwrap()
        );
        let entries: Vec<_> = std::fs::read_dir(installed(&home.path).parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from(UUID)]);
    }

    #[test]
    fn refuses_links_and_downgrades() {
        let home = TempDir::new("t3-gnome-setup-test-").unwrap();
        let target = installed(&home.path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(bundle(), &target).unwrap();
        assert!(install_bundle(&paths(&home)).unwrap_err().contains("regular directory"));
        std::fs::remove_file(&target).unwrap();
        install_bundle(&paths(&home)).unwrap();
        std::fs::write(
            target.join("metadata.json"),
            serde_json::json!({"uuid": UUID, "version": 99, "shell-version": ["50"]}).to_string(),
        )
        .unwrap();
        assert!(install_bundle(&paths(&home)).unwrap_err().contains("newer extension"));
    }

    #[test]
    fn reports_setup_states() {
        for (shell, status) in [
            (Shell { state: Some(1.), version: Some(3.), ..Shell::default() }, ExtensionStatus::Enabled),
            (
                Shell { state: Some(1.), version: Some(2.), shell: Some("51.0"), ..Shell::default() },
                ExtensionStatus::UpdateRequired,
            ),
            (
                Shell { state: Some(2.), version: Some(3.), disabled: true, ..Shell::default() },
                ExtensionStatus::ExtensionsDisabled,
            ),
            (Shell { shell: Some("52.0"), ..Shell::default() }, ExtensionStatus::Unsupported),
        ] {
            let home = TempDir::new("t3-gnome-setup-test-").unwrap();
            let (setup, bus) = setup(shell, &home.path);
            assert_eq!(block_on(setup.state()).status, status);
            let mut members = bus.members();
            members.sort();
            assert_eq!(members, vec!["GetAll", "GetExtensionInfo"]);
            setup.close();
        }
    }

    #[test]
    fn local_installs_and_updates_need_a_login() {
        let home = TempDir::new("t3-gnome-setup-test-").unwrap();
        install_bundle(&paths(&home)).unwrap();
        for shell in [Shell::default(), Shell { state: Some(1.), version: Some(1.), ..Shell::default() }] {
            let (setup, _) = setup(shell, &home.path);
            assert_eq!(block_on(setup.state()).status, ExtensionStatus::RestartRequired);
        }
        let (setup, _) = setup(Shell { state: Some(2.), version: Some(3.), ..Shell::default() }, &home.path);
        assert_eq!(block_on(setup.state()).status, ExtensionStatus::Disabled);
    }

    #[test]
    fn never_changes_the_global_user_extensions_preference() {
        let home = TempDir::new("t3-gnome-setup-test-").unwrap();
        let (setup, bus) = setup(Shell { state: Some(2.), version: Some(3.), disabled: true, ..Shell::default() }, &home.path);
        assert!(block_on(setup.perform(GnomeAction::Enable)).unwrap_err().contains("GNOME has disabled"));
        assert!(bus.members().iter().all(|m| m.starts_with("Get")));
    }

    #[test]
    fn surfaces_rejection_and_disconnect() {
        let home = TempDir::new("t3-gnome-setup-test-").unwrap();
        let (setup, bus) = setup(
            Shell { state: Some(2.), version: Some(3.), rejected: true, ..Shell::default() },
            &home.path,
        );
        assert!(block_on(setup.perform(GnomeAction::Enable)).unwrap_err().contains("Sign out"));
        bus.fail("Session bus disconnected");
        assert_eq!(
            block_on(setup.state()),
            ExtensionState {
                status: ExtensionStatus::Error,
                message: "Session bus disconnected".into(),
            }
        );
    }
}
