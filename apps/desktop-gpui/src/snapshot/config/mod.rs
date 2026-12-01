//! The consent-gated Niri and Hyprland config change (`CaptureShortcutConfig.ts`): a preview
//! reads without writing, and only that exact proposal can be applied, after every file it read
//! is checked again.

pub mod edit;
pub mod kdl;

use crate::snapshot::linux::exec::{Exec, Limits, SharedExec};
use crate::snapshot::state::{ConfigApplied, ConfigPreview, ConfigRequest};
use edit::Format;
use futures_lite::future::Boxed as BoxFuture;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_FILES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {
    Niri,
    Hyprland,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub desktop: Desktop,
    pub path: PathBuf,
    pub app_id: String,
}

/// `niriCaptureConfigPath`.
pub fn niri_config_path(home: &Path, env: &crate::snapshot::linux::session::Env) -> PathBuf {
    if let Some(path) = env("NIRI_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    env("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("niri")
        .join("config.kdl")
}

#[derive(Clone, Debug)]
struct Snapshot {
    path: PathBuf,
    resolved: PathBuf,
    text: String,
    bytes: Vec<u8>,
    ino: u64,
    mode: u32,
    uid: u32,
}

fn read_snapshot(path: &Path) -> Result<Snapshot, std::io::Error> {
    use std::io::Read;
    let resolved = std::fs::canonicalize(path)?;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&resolved)?;
    let meta = file.metadata()?;
    let too_big = || std::io::Error::new(std::io::ErrorKind::InvalidData, "Choose a config file smaller than 1 MB.");
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    file.by_ref().take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    let text = String::from_utf8(bytes.clone())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "Choose a text config file."))?;
    if text.contains('\0') {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Choose a text config file."));
    }
    Ok(Snapshot {
        path: path.to_owned(),
        resolved,
        text,
        bytes,
        ino: meta.ino(),
        mode: meta.mode(),
        uid: meta.uid(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyprlandBinding {
    pub modmask: u32,
    pub key: String,
    pub dispatcher: String,
    pub arg: String,
}

/// The compositor tools a change consults; tests replace them.
pub trait Tools: Send + Sync + 'static {
    fn validate_niri(&self, path: PathBuf) -> BoxFuture<Result<(), String>>;
    fn hyprland_bindings(&self) -> BoxFuture<Result<Vec<HyprlandBinding>, String>>;
    fn reload_hyprland(&self) -> BoxFuture<Result<(), String>>;
}

pub struct SystemTools(pub SharedExec);

const QUICK: Limits = Limits {
    timeout: Duration::from_secs(5),
    max_output: 64 * 1024,
};

impl Tools for SystemTools {
    fn validate_niri(&self, path: PathBuf) -> BoxFuture<Result<(), String>> {
        let exec = self.0.clone();
        Box::pin(async move {
            exec.run(
                "niri".into(),
                vec!["validate".into(), "--config".into(), path.to_string_lossy().into_owned()],
                QUICK,
                None,
            )
            .await
            .map(|_| ())
            .map_err(|_| {
                "Niri couldn't validate the proposed config. Nothing was changed. Check your config in Advanced.".into()
            })
        })
    }

    fn hyprland_bindings(&self) -> BoxFuture<Result<Vec<HyprlandBinding>, String>> {
        let exec = self.0.clone();
        Box::pin(async move {
            let output = exec
                .run(
                    "hyprctl".into(),
                    vec!["-j".into(), "binds".into()],
                    Limits {
                        timeout: Duration::from_secs(5),
                        max_output: MAX_BYTES as usize,
                    },
                    None,
                )
                .await
                .map_err(|f| f.stderr)?;
            let list: Vec<serde_json::Value> = serde_json::from_str(&output).map_err(|e| e.to_string())?;
            list.iter()
                .map(|item| {
                    let text = |key: &str| item.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
                    Ok(HyprlandBinding {
                        modmask: item
                            .get("modmask")
                            .and_then(serde_json::Value::as_f64)
                            .ok_or("Invalid bindings.")? as u32,
                        key: text("key").ok_or("Invalid bindings.")?,
                        dispatcher: text("dispatcher").ok_or("Invalid bindings.")?,
                        arg: text("arg").ok_or("Invalid bindings.")?,
                    })
                })
                .collect()
        })
    }

    fn reload_hyprland(&self) -> BoxFuture<Result<(), String>> {
        let exec = self.0.clone();
        Box::pin(async move {
            exec.run("hyprctl".into(), vec!["reload".into()], QUICK, None)
                .await
                .map_err(|f| f.stderr)?;
            let errors = exec
                .run("hyprctl".into(), vec!["configerrors".into()], QUICK, None)
                .await
                .map_err(|f| f.stderr)?;
            if errors.trim().is_empty() {
                Ok(())
            } else {
                Err("Hyprland reported config errors.".into())
            }
        })
    }
}

struct Pending {
    preview: ConfigPreview,
    target: Target,
    files: Vec<Snapshot>,
    missing: Vec<PathBuf>,
    check_hyprland_keys: bool,
}

/// `CaptureShortcutConfig`.
pub struct ShortcutConfig {
    home: PathBuf,
    tools: Arc<dyn Tools>,
    pending: Mutex<Option<Pending>>,
    applying: Mutex<bool>,
}

fn changed() -> String {
    "Your config changed since this preview. Review changes again before saving.".into()
}

impl ShortcutConfig {
    pub fn new(home: PathBuf, tools: Arc<dyn Tools>) -> Self {
        ShortcutConfig {
            home,
            tools,
            pending: Mutex::default(),
            applying: Mutex::new(false),
        }
    }

    pub fn system(home: PathBuf, exec: Arc<dyn Exec>) -> Self {
        ShortcutConfig::new(home, Arc::new(SystemTools(exec)))
    }

    fn applying(&self) -> bool {
        self.applying.lock().map(|a| *a).unwrap_or(true)
    }

    async fn check_hyprland_keys(&self, app_id: &str, shortcut: &str) -> Result<(), String> {
        let keys = edit::keys(Some(shortcut))?;
        let bindings = self.tools.hyprland_bindings().await.map_err(|_| {
            "Couldn't check Hyprland's current shortcuts. Try again from your Hyprland session.".to_owned()
        })?;
        let ours = format!("{app_id}:capture-window");
        if bindings.iter().any(|binding| {
            binding.modmask == keys.mask
                && binding.key.to_uppercase() == keys.key
                && !(binding.dispatcher == "global" && binding.arg == ours)
        }) {
            return Err(format!("{} is already used by Hyprland. Choose another shortcut.", keys.label));
        }
        Ok(())
    }

    pub async fn preview(&self, target: Target, request: ConfigRequest) -> Result<ConfigPreview, String> {
        if self.applying() {
            return Err("Wait for the current config change to finish.".into());
        }
        if let Ok(mut pending) = self.pending.lock() {
            *pending = None;
        }
        let root = read_snapshot(&target.path)
            .map_err(|_| "Couldn't read your settings file. Choose a different file in Advanced.".to_owned())?;
        if root.uid != unsafe { libc::getuid() } || root.resolved.to_string_lossy().contains("/omarchy/default/") {
            return Err("Choose your own config, not system or Omarchy defaults.".into());
        }
        let path_text = target.path.to_string_lossy();
        let format = match target.desktop {
            Desktop::Niri => Format::Niri,
            Desktop::Hyprland if path_text.ends_with(".lua") => Format::HyprlandLua,
            Desktop::Hyprland => Format::Hyprland,
        };
        let suffix = match format {
            Format::Niri => ".kdl",
            Format::HyprlandLua => ".lua",
            Format::Hyprland => ".conf",
        };
        if !path_text.ends_with(suffix) {
            return Err("Choose a .kdl Niri config or a .conf/.lua Hyprland config.".into());
        }
        let edited = edit::edit(&root.text, format, &target.app_id, request.install, request.shortcut.as_deref())?;
        // Lua bindings appear as opaque callbacks, including our own unchanged shortcut.
        let check_hyprland_keys = request.install
            && (format == Format::Hyprland || (format == Format::HyprlandLua && edited.after != root.text));
        let mut files = vec![root.clone()];
        let mut missing = Vec::new();
        if target.desktop == Desktop::Niri {
            self.visit_includes(&root, 0, &mut files, &mut missing, &target, &request, &edited.shortcut)?;
        } else if check_hyprland_keys {
            self.check_hyprland_keys(&target.app_id, &edited.shortcut).await?;
        }
        let preview = ConfigPreview {
            id: uuid::Uuid::new_v4().to_string(),
            path: root.path.to_string_lossy().into_owned(),
            resolved_path: root.resolved.to_string_lossy().into_owned(),
            before: root.text.clone(),
            after: edited.after,
            shortcut: edited.shortcut,
            install: request.install,
        };
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some(Pending {
                preview: preview.clone(),
                target,
                files,
                missing,
                check_hyprland_keys,
            });
        }
        Ok(preview)
    }

    #[allow(clippy::too_many_arguments)]
    fn visit_includes(
        &self,
        file: &Snapshot,
        depth: usize,
        files: &mut Vec<Snapshot>,
        missing: &mut Vec<PathBuf>,
        target: &Target,
        request: &ConfigRequest,
        shortcut: &str,
    ) -> Result<(), String> {
        let size: usize = files.iter().map(|f| f.bytes.len()).sum();
        if depth > 10 || files.len() > MAX_FILES || size as u64 > MAX_BYTES {
            return Err("This config has too many included files. Use manual setup in Advanced.".into());
        }
        for include in edit::niri_includes(&file.text)? {
            if include.path.contains('$') || include.path.contains(['*', '?', '[', ']']) {
                return Err("This config uses a dynamic include. Use manual setup in Advanced.".into());
            }
            let path = match include.path.strip_prefix("~/") {
                Some(rest) => self.home.join(rest),
                None => file.path.parent().unwrap_or(Path::new("/")).join(&include.path),
            };
            let path = normalize(&path);
            let child = match read_snapshot(&path) {
                Ok(child) => child,
                Err(error) if include.optional && error.kind() == std::io::ErrorKind::NotFound => {
                    missing.push(path);
                    continue;
                }
                Err(_) => {
                    return Err("Couldn't read an included Niri config. Check its location in Advanced.".into());
                }
            };
            if files.iter().any(|f| f.resolved == child.resolved) {
                continue;
            }
            files.push(child.clone());
            if request.install && edit::niri_conflict(&child.text, &target.app_id, shortcut)? {
                return Err(format!(
                    "{shortcut} is already used in {}. Choose another shortcut.",
                    child.path.to_string_lossy()
                ));
            }
            self.visit_includes(&child, depth + 1, files, missing, target, request, shortcut)?;
        }
        Ok(())
    }

    pub async fn apply(&self, id: &str, desktop: Desktop) -> Result<ConfigApplied, String> {
        let pending = {
            let mut applying = self.applying.lock().map_err(|_| changed())?;
            let mut slot = self.pending.lock().map_err(|_| changed())?;
            if *applying
                || slot
                    .as_ref()
                    .is_none_or(|p| p.preview.id != id || p.target.desktop != desktop)
            {
                return Err("This preview expired. Review changes again before saving.".into());
            }
            *applying = true;
            slot.take()
        };
        let Some(pending) = pending else {
            return Err("This preview expired. Review changes again before saving.".into());
        };
        let result = self.write(&pending, desktop).await;
        if let Ok(mut applying) = self.applying.lock() {
            *applying = false;
        }
        result
    }

    async fn write(&self, pending: &Pending, desktop: Desktop) -> Result<ConfigApplied, String> {
        let unchanged = || -> Result<(), String> {
            for path in &pending.missing {
                if std::fs::symlink_metadata(path).map_or_else(|e| e.kind() != std::io::ErrorKind::NotFound, |_| true) {
                    return Err(changed());
                }
            }
            for original in &pending.files {
                let current = read_snapshot(&original.path).map_err(|_| changed())?;
                if current.resolved != original.resolved
                    || current.ino != original.ino
                    || current.mode != original.mode
                    || current.bytes != original.bytes
                {
                    return Err(
                        "Your config changed since this preview. Nothing was saved. Review changes again before saving."
                            .into(),
                    );
                }
            }
            Ok(())
        };
        let preview = &pending.preview;
        let Some(root) = pending.files.first() else {
            return Err(changed());
        };
        unchanged()?;
        if pending.check_hyprland_keys {
            self.check_hyprland_keys(&pending.target.app_id, &preview.shortcut).await?;
        }
        if preview.before == preview.after {
            return Ok(ConfigApplied {
                backup_path: None,
                warning: None,
            });
        }
        let directory = root.resolved.parent().unwrap_or(Path::new("/")).to_owned();
        let name = format!(".t3-capture-{}.tmp", uuid::Uuid::new_v4());
        let temporary = directory.join(&name);
        let mode = root.mode & 0o777;
        let staged = Staged(temporary.clone());
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&temporary)
                .map_err(|e| e.to_string())?;
            file.write_all(preview.after.as_bytes()).map_err(|e| e.to_string())?;
        }
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
        if desktop == Desktop::Niri {
            // Niri resolves includes against the selected path, not a dotfile link's target.
            let validation = root.path.parent().unwrap_or(Path::new("/")).join(&name);
            if normalize(&validation) == normalize(&temporary) {
                self.tools.validate_niri(temporary.clone()).await?;
            } else {
                std::os::unix::fs::symlink(&temporary, &validation).map_err(|e| e.to_string())?;
                let validated = self.tools.validate_niri(validation.clone()).await;
                let _ = std::fs::remove_file(&validation);
                validated?;
            }
        }
        unchanged()?;
        let backup = format!(
            "{}.t3-capture-backup-{}",
            root.resolved.to_string_lossy(),
            uuid::Uuid::new_v4()
        );
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&backup)
                .map_err(|e| e.to_string())?;
            file.write_all(&root.bytes).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&temporary, &root.resolved).map_err(|e| e.to_string())?;
        staged.disarm();
        let mut warning = None;
        if desktop == Desktop::Hyprland && self.tools.reload_hyprland().await.is_err() {
            warning = Some(
                "Config saved, but Hyprland couldn't reload it cleanly. Check hyprctl configerrors, then run hyprctl reload."
                    .into(),
            );
        }
        Ok(ConfigApplied {
            backup_path: Some(backup),
            warning,
        })
    }
}

/// Removes the staged file unless it was moved into place.
struct Staged(PathBuf);

impl Staged {
    fn disarm(self) {
        std::mem::forget(self);
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `path.resolve` without touching the filesystem.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::linux::session::TempDir;
    use crate::snapshot::runtime::block_on;

    const APP: &str = "com.t3tools.T3Code";

    type Validate = Box<dyn FnMut(&Path) -> Result<(), String> + Send>;

    #[derive(Default)]
    struct FakeTools {
        validate: Mutex<Option<Validate>>,
        validations: Mutex<usize>,
        bindings: Mutex<Vec<HyprlandBinding>>,
        reloads: Mutex<usize>,
    }

    impl Tools for FakeTools {
        fn validate_niri(&self, path: PathBuf) -> BoxFuture<Result<(), String>> {
            *self.validations.lock().unwrap() += 1;
            let result = self.validate.lock().unwrap().as_mut().map_or(Ok(()), |v| v(&path));
            Box::pin(async move { result })
        }
        fn hyprland_bindings(&self) -> BoxFuture<Result<Vec<HyprlandBinding>, String>> {
            let bindings = self.bindings.lock().unwrap().clone();
            Box::pin(async move { Ok(bindings) })
        }
        fn reload_hyprland(&self) -> BoxFuture<Result<(), String>> {
            *self.reloads.lock().unwrap() += 1;
            Box::pin(async { Ok(()) })
        }
    }

    struct Fixture {
        dir: TempDir,
        path: PathBuf,
        tools: Arc<FakeTools>,
        setup: ShortcutConfig,
    }

    fn fixture() -> Fixture {
        let dir = TempDir::new("t3-capture-config-").unwrap();
        let path = dir.path.join("config.kdl");
        std::fs::write(&path, "binds {\n    Mod+Q { quit; }\n}\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let tools = Arc::new(FakeTools::default());
        let setup = ShortcutConfig::new(dirs::home_dir().unwrap_or_default(), tools.clone());
        Fixture { dir, path, tools, setup }
    }

    fn niri(f: &Fixture) -> Target {
        Target {
            desktop: Desktop::Niri,
            path: f.path.clone(),
            app_id: APP.into(),
        }
    }

    fn hyprland(f: &Fixture, name: &str) -> Target {
        Target {
            desktop: Desktop::Hyprland,
            path: f.dir.path.join(name),
            app_id: APP.into(),
        }
    }

    fn install() -> ConfigRequest {
        ConfigRequest {
            install: true,
            shortcut: None,
        }
    }

    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn binding(key: &str, dispatcher: &str, arg: &str) -> HyprlandBinding {
        HyprlandBinding {
            modmask: 5,
            key: key.into(),
            dispatcher: dispatcher.into(),
            arg: arg.into(),
        }
    }

    #[test]
    fn reads_without_writing_then_applies_only_the_approved_diff() {
        let f = fixture();
        let before = std::fs::read_to_string(&f.path).unwrap();
        let preview = block_on(f.setup.preview(niri(&f), install())).unwrap();
        assert_eq!(std::fs::read_to_string(&f.path).unwrap(), before);
        assert_eq!(listing(&f.dir.path), vec!["config.kdl"]);
        assert_eq!(*f.tools.validations.lock().unwrap(), 0);
        assert_eq!(preview.before, before);
        assert!(preview.after.contains("Ctrl+Shift+2"));
        let applied = block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap();
        assert_eq!(std::fs::read_to_string(&f.path).unwrap(), preview.after);
        assert_eq!(std::fs::read_to_string(applied.backup_path.unwrap()).unwrap(), before);
        assert_eq!(std::fs::metadata(&f.path).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(*f.tools.validations.lock().unwrap(), 1);
        assert!(block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap_err().contains("expired"));
    }

    #[test]
    fn rechecks_hyprland_conflicts_before_writing() {
        let f = fixture();
        let target = hyprland(&f, "hyprland.conf");
        std::fs::write(&target.path, "# unchanged\n").unwrap();
        let preview = block_on(f.setup.preview(target.clone(), install())).unwrap();
        *f.tools.bindings.lock().unwrap() = vec![binding("2", "exec", "kitty")];
        assert!(block_on(f.setup.apply(&preview.id, Desktop::Hyprland)).unwrap_err().contains("already used"));
        assert_eq!(std::fs::read_to_string(&target.path).unwrap(), preview.before);
    }

    #[test]
    fn notices_an_optional_include_created_while_the_diff_is_open() {
        let f = fixture();
        std::fs::write(&f.path, "binds {\n    Mod+Q { quit; }\n}\ninclude optional=true \"later.kdl\"\n").unwrap();
        let preview = block_on(f.setup.preview(niri(&f), install())).unwrap();
        std::fs::write(f.dir.path.join("later.kdl"), "binds {\n Ctrl+Shift+2 { quit; }\n}\n").unwrap();
        assert!(block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap_err().contains("changed since"));
        assert_eq!(std::fs::read_to_string(&f.path).unwrap(), preview.before);
    }

    #[test]
    fn does_not_overwrite_edits_made_after_preview() {
        let f = fixture();
        let preview = block_on(f.setup.preview(niri(&f), install())).unwrap();
        let edited = format!("{}// edited elsewhere\n", preview.before);
        std::fs::write(&f.path, &edited).unwrap();
        assert!(block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap_err().contains("changed since"));
        assert_eq!(std::fs::read_to_string(&f.path).unwrap(), edited);
        assert_eq!(listing(&f.dir.path), vec!["config.kdl"]);
    }

    #[test]
    fn rechecks_after_validation_and_cleans_the_staged_file() {
        let f = fixture();
        let preview = block_on(f.setup.preview(niri(&f), install())).unwrap();
        let path = f.path.clone();
        *f.tools.validate.lock().unwrap() = Some(Box::new(move |_| {
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, format!("{text}// keep this\n")).unwrap();
            Ok(())
        }));
        assert!(block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap_err().contains("changed since"));
        assert_eq!(listing(&f.dir.path), vec!["config.kdl"]);
        assert!(std::fs::read_to_string(&f.path).unwrap().contains("keep this"));
    }

    #[test]
    fn preserves_symlinked_dotfiles_and_names_their_target() {
        let f = fixture();
        let link = f.dir.path.join("linked.kdl");
        std::os::unix::fs::symlink(&f.path, &link).unwrap();
        let mut target = niri(&f);
        target.path = link.clone();
        let preview = block_on(f.setup.preview(target, install())).unwrap();
        assert_eq!(preview.path, link.to_string_lossy());
        assert_eq!(preview.resolved_path, f.path.to_string_lossy());
        block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&link).unwrap(), preview.after);
    }

    #[test]
    fn refuses_a_symlink_retargeted_since_preview() {
        let f = fixture();
        let link = f.dir.path.join("linked.kdl");
        let other = f.dir.path.join("other.kdl");
        std::fs::write(&other, "binds {}\n").unwrap();
        std::os::unix::fs::symlink(&f.path, &link).unwrap();
        let mut target = niri(&f);
        target.path = link.clone();
        let preview = block_on(f.setup.preview(target, install())).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap_err().contains("changed since"));
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "binds {}\n");
    }

    #[test]
    fn validates_symlinked_configs_from_their_original_directory() {
        let f = fixture();
        let active = f.dir.path.join("active");
        std::fs::create_dir(&active).unwrap();
        let link = active.join("config.kdl");
        std::os::unix::fs::symlink(&f.path, &link).unwrap();
        std::fs::write(&f.path, "binds {\n    Mod+Q { quit; }\n}\ninclude \"keys.kdl\"\n").unwrap();
        std::fs::write(active.join("keys.kdl"), "binds {}\n").unwrap();
        let expected = active.clone();
        *f.tools.validate.lock().unwrap() = Some(Box::new(move |file| {
            assert_eq!(file.parent().unwrap(), expected);
            assert!(std::fs::read_to_string(file).unwrap().contains("Ctrl+Shift+2"));
            assert_eq!(std::fs::read_to_string(file.parent().unwrap().join("keys.kdl")).unwrap(), "binds {}\n");
            Ok(())
        }));
        let mut target = niri(&f);
        target.path = link.clone();
        let preview = block_on(f.setup.preview(target, install())).unwrap();
        block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap();
        assert_eq!(listing(&active), vec!["config.kdl", "keys.kdl"]);
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    }

    #[test]
    fn does_not_apply_invalid_niri_configs() {
        let f = fixture();
        let preview = block_on(f.setup.preview(niri(&f), install())).unwrap();
        *f.tools.validate.lock().unwrap() = Some(Box::new(|_| Err("Invalid config".into())));
        assert!(block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap_err().contains("Invalid config"));
        assert_eq!(std::fs::read_to_string(&f.path).unwrap(), preview.before);
        assert_eq!(listing(&f.dir.path), vec!["config.kdl"]);
    }

    #[test]
    fn leaves_configured_files_unchanged_without_a_backup() {
        let f = fixture();
        let line = edit::binding(Format::Niri, APP, "Ctrl+Alt+Y").unwrap();
        std::fs::write(&f.path, format!("binds {{ {line} }}")).unwrap();
        let preview = block_on(f.setup.preview(niri(&f), install())).unwrap();
        assert_eq!(preview.after, preview.before);
        assert_eq!(preview.shortcut, "Ctrl+Alt+Y");
        assert_eq!(
            block_on(f.setup.apply(&preview.id, Desktop::Niri)).unwrap(),
            ConfigApplied {
                backup_path: None,
                warning: None
            }
        );
        assert_eq!(listing(&f.dir.path), vec!["config.kdl"]);
    }

    #[test]
    fn accepts_an_unchanged_capture_shortcut_reported_as_a_lua_callback() {
        let f = fixture();
        let target = hyprland(&f, "bindings.lua");
        let before = format!("{}\n", edit::binding(Format::HyprlandLua, APP, "Ctrl+Shift+2").unwrap());
        std::fs::write(&target.path, &before).unwrap();
        *f.tools.bindings.lock().unwrap() = vec![binding("2", "__lua", "92")];
        let preview = block_on(f.setup.preview(target.clone(), install())).unwrap();
        assert_eq!(preview.after, before);
        assert_eq!(preview.shortcut, "Ctrl+Shift+2");
        assert_eq!(
            block_on(f.setup.apply(&preview.id, Desktop::Hyprland)).unwrap(),
            ConfigApplied {
                backup_path: None,
                warning: None
            }
        );
        assert_eq!(std::fs::read_to_string(&target.path).unwrap(), before);
        assert_eq!(listing(&f.dir.path), vec!["bindings.lua", "config.kdl"]);
        assert_eq!(*f.tools.reloads.lock().unwrap(), 0);
        let unchanged = block_on(f.setup.preview(target.clone(), install())).unwrap();
        let edited = format!("{before}-- edited elsewhere\n");
        std::fs::write(&target.path, &edited).unwrap();
        assert!(block_on(f.setup.apply(&unchanged.id, Desktop::Hyprland)).unwrap_err().contains("changed since"));
        assert_eq!(std::fs::read_to_string(&target.path).unwrap(), edited);
    }

    #[test]
    fn checks_unchanged_hyprland_conf_shortcuts_for_conflicts() {
        for at_apply in [false, true] {
            let f = fixture();
            let target = hyprland(&f, "hyprland.conf");
            let before = format!("{}\n", edit::binding(Format::Hyprland, APP, "Ctrl+Shift+2").unwrap());
            std::fs::write(&target.path, &before).unwrap();
            let own = binding("2", "global", &format!("{APP}:capture-window"));
            *f.tools.bindings.lock().unwrap() = vec![own.clone()];
            let unchanged = block_on(f.setup.preview(target.clone(), install())).unwrap();
            assert_eq!(unchanged.after, before);
            assert_eq!(
                block_on(f.setup.apply(&unchanged.id, Desktop::Hyprland)).unwrap(),
                ConfigApplied {
                    backup_path: None,
                    warning: None
                }
            );
            let preview = at_apply.then(|| block_on(f.setup.preview(target.clone(), install())).unwrap());
            *f.tools.bindings.lock().unwrap() = vec![own, binding("2", "exec", "kitty")];
            let error = match preview {
                Some(preview) => block_on(f.setup.apply(&preview.id, Desktop::Hyprland)).unwrap_err(),
                None => block_on(f.setup.preview(target.clone(), install())).unwrap_err(),
            };
            assert!(error.contains("already used"));
            assert_eq!(std::fs::read_to_string(&target.path).unwrap(), before);
            assert_eq!(listing(&f.dir.path), vec!["config.kdl", "hyprland.conf"]);
            assert_eq!(*f.tools.reloads.lock().unwrap(), 0);
        }
    }

    #[test]
    fn rejects_moving_the_shortcut_onto_another_lua_callbacks_keys() {
        let f = fixture();
        let target = hyprland(&f, "bindings.lua");
        let before = format!("{}\n", edit::binding(Format::HyprlandLua, APP, "Ctrl+Alt+Y").unwrap());
        std::fs::write(&target.path, &before).unwrap();
        let request = ConfigRequest {
            install: true,
            shortcut: Some("Ctrl+Shift+2".into()),
        };
        let occupied = vec![binding("2", "__lua", "93")];
        *f.tools.bindings.lock().unwrap() = occupied.clone();
        assert!(block_on(f.setup.preview(target.clone(), request.clone())).unwrap_err().contains("already used"));
        f.tools.bindings.lock().unwrap().clear();
        let preview = block_on(f.setup.preview(target.clone(), request)).unwrap();
        *f.tools.bindings.lock().unwrap() = occupied;
        assert!(block_on(f.setup.apply(&preview.id, Desktop::Hyprland)).unwrap_err().contains("already used"));
        assert_eq!(std::fs::read_to_string(&target.path).unwrap(), before);
    }

    #[test]
    fn detects_conflicts_in_included_niri_configs() {
        let f = fixture();
        std::fs::write(&f.path, "binds {\n    Mod+Q { quit; }\n}\ninclude \"keys.kdl\"\n").unwrap();
        std::fs::write(f.dir.path.join("keys.kdl"), "binds { Shift+Ctrl+2 { quit; } }").unwrap();
        assert!(block_on(f.setup.preview(niri(&f), install())).unwrap_err().contains("already used"));
        assert_eq!(listing(&f.dir.path), vec!["config.kdl", "keys.kdl"]);
    }

    #[test]
    fn does_not_edit_omarchys_shipped_defaults() {
        let f = fixture();
        let defaults = f.dir.path.join("omarchy").join("default").join("hypr");
        std::fs::create_dir_all(&defaults).unwrap();
        let file = defaults.join("bindings.conf");
        std::fs::write(&file, "# defaults\n").unwrap();
        let target = Target {
            desktop: Desktop::Hyprland,
            path: file,
            app_id: APP.into(),
        };
        assert!(block_on(f.setup.preview(target, install())).unwrap_err().contains("not system or Omarchy"));
    }
}
