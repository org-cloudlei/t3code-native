//! Installing a downloaded update once the app has stopped its server, as electron-updater's
//! `quitAndInstall` does per platform (`AppImageUpdater`, `DebUpdater`, `NsisUpdater`, and
//! Squirrel.Mac for the zip), and the markers `DesktopUpdates.ts` leaves for the next launch.

use super::package::Kind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// `DESKTOP_UPDATE_RESTART_MARKER_FILE`, `DESKTOP_UPDATE_IN_PROGRESS_MARKER_FILE` and
/// `DESKTOP_UPDATE_INSTALL_RECORD_FILE`, in `<T3 home>/runtime`.
pub const RESTART_MARKER: &str = "desktop-update-restart";
pub const IN_PROGRESS_MARKER: &str = "desktop-update-in-progress";
pub const INSTALL_RECORD: &str = "desktop-update-install.json";
const IN_PROGRESS_TTL_MS: i64 = 60_000;

pub fn runtime_dir() -> PathBuf {
    crate::backend::t3_home().join("runtime")
}

/// What the quit installs.
#[derive(Clone, Debug)]
pub struct Pending {
    pub kind: Kind,
    pub file: PathBuf,
    pub runtime: PathBuf,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);

/// Tests that queue an install take turns with the one queue.
#[cfg(test)]
pub static QUEUE_LOCK: Mutex<()> = Mutex::new(());

/// Marks the install in progress and queues it for the quit that follows.
pub fn schedule(pending: Pending, from: &str, target: &str) {
    let runtime = &pending.runtime;
    let _ = std::fs::create_dir_all(runtime);
    let _ = std::fs::write(runtime.join(RESTART_MARKER), "");
    let started = chrono::Utc::now().timestamp_millis();
    let marker = serde_json::json!({"startedAt": started, "expiresAt": started + IN_PROGRESS_TTL_MS});
    let temp = runtime.join(format!("{IN_PROGRESS_MARKER}.tmp"));
    if std::fs::write(&temp, marker.to_string()).is_ok() {
        let _ = std::fs::rename(&temp, runtime.join(IN_PROGRESS_MARKER));
    }
    let _ = std::fs::remove_file(&temp);
    let record = super::machine::InstallRecord { from_version: from.to_owned(), target_version: target.to_owned() };
    if let Ok(json) = serde_json::to_vec(&record) {
        let _ = std::fs::write(runtime.join(INSTALL_RECORD), json);
    }
    if let Ok(mut slot) = PENDING.lock() {
        *slot = Some(pending);
    }
}

/// Forgets a queued install and its markers (`resetInstallAction`).
#[cfg(test)]
pub fn cancel(runtime: &Path) {
    if let Ok(mut slot) = PENDING.lock() {
        *slot = None;
    }
    for name in [RESTART_MARKER, IN_PROGRESS_MARKER, INSTALL_RECORD] {
        let _ = std::fs::remove_file(runtime.join(name));
    }
}

/// Reads and clears the last install's record (`readNotAppliedInstallVersion`).
pub fn not_applied_version(runtime: &Path, app_version: &str) -> Option<String> {
    let path = runtime.join(INSTALL_RECORD);
    let record = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<super::machine::InstallRecord>(&bytes).ok());
    let found = record.as_ref().and_then(|r| super::machine::not_applied_install_version(r, app_version));
    if found.is_none() {
        let _ = std::fs::remove_file(&path);
    }
    found
}

/// Runs the queued install after the server stopped and starts what should run next: the new
/// version, or this one again when the install failed, whose next launch then reports the
/// update did not apply. Returns whether anything was queued.
pub fn run_pending() -> bool {
    let Some(pending) = PENDING.lock().ok().and_then(|mut slot| slot.take()) else {
        return false;
    };
    if let Err(error) = install(&pending) {
        eprintln!("desktop-updater: the update did not install: {error}");
        for name in [RESTART_MARKER, IN_PROGRESS_MARKER] {
            let _ = std::fs::remove_file(pending.runtime.join(name));
        }
        relaunch_current(&pending.kind);
    }
    true
}

#[cfg(unix)]
fn detach(command: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt as _;
    command.process_group(0)
}

#[cfg(not(unix))]
fn detach(command: &mut Command) -> &mut Command {
    command
}

fn spawn(command: &mut Command) -> Result<(), String> {
    detach(command).spawn().map(drop).map_err(|e| format!("{e}"))
}

/// The AppImage runtime hands its keepalive pipe to the app without close-on-exec; a relaunch
/// that inherits it keeps the old mount alive, so bash closes every inherited descriptor first.
#[cfg(target_os = "linux")]
fn without_inherited_descriptors(program: &Path) -> Command {
    const CLOSE_INHERITED_FDS_THEN_EXEC: &str = r#"for fd in /proc/self/fd/*; do fd=${fd##*/}; case $fd in *[!0-9]*|[012]) ;; *) eval "exec $fd>&-" ;; esac; done; exec "$@""#;
    let mut command = Command::new("bash");
    command.args(["-p", "-c", CLOSE_INHERITED_FDS_THEN_EXEC]).arg(program).arg(program);
    command
}

fn relaunch_current(kind: &Kind) {
    let target = match kind {
        Kind::AppImage(appimage) => Some(appimage.clone()),
        Kind::MacApp(bundle) => {
            let _ = spawn(Command::new("open").arg("-n").arg(bundle));
            None
        }
        _ => super::package::exe().map(Path::to_owned),
    };
    if let Some(target) = target {
        #[cfg(target_os = "linux")]
        let _ = spawn(&mut without_inherited_descriptors(&target));
        #[cfg(not(target_os = "linux"))]
        let _ = spawn(&mut Command::new(target));
    }
}

fn install(pending: &Pending) -> Result<(), String> {
    match &pending.kind {
        Kind::AppImage(appimage) => install_appimage(appimage, &pending.file),
        Kind::Deb => install_deb(&pending.file),
        Kind::Nsis => spawn(Command::new(&pending.file).args(["--updated", "/S", "--force-run"])),
        Kind::MacApp(bundle) => install_mac(bundle, &pending.file),
        Kind::Unmanaged => Err("this install is not an AppImage, .deb, NSIS or macOS app".into()),
    }
}

/// `AppImageUpdater.doInstall`: the new image keeps a custom (unversioned) name, else takes its
/// own; then it starts with `APPIMAGE_SILENT_INSTALL`.
fn appimage_destination(appimage: &Path, downloaded: &Path) -> PathBuf {
    let existing = appimage.file_name().unwrap_or_default();
    let new_name = downloaded.file_name().unwrap_or_default();
    let versioned = regex::Regex::new(r"\d+\.\d+\.\d+").is_ok_and(|re| re.is_match(&existing.to_string_lossy()));
    if existing == new_name || !versioned {
        appimage.to_owned()
    } else {
        appimage.with_file_name(new_name)
    }
}

fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Across file systems: copy beside the target, then swap it in.
    let temp = to.with_extension("t3-update");
    std::fs::copy(from, &temp).map_err(|e| format!("copy {}: {e}", from.display()))?;
    std::fs::rename(&temp, to).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("replace {}: {e}", to.display())
    })?;
    let _ = std::fs::remove_file(from);
    Ok(())
}

fn install_appimage(appimage: &Path, downloaded: &Path) -> Result<(), String> {
    if !appimage.is_absolute() || appimage.as_os_str().to_string_lossy().contains('\0') {
        return Err(format!("APPIMAGE env is not a valid absolute path: \"{}\"", appimage.display()));
    }
    let destination = appimage_destination(appimage, downloaded);
    move_file(downloaded, &destination)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(0o755));
    }
    if destination != appimage {
        let _ = std::fs::remove_file(appimage);
    }
    #[cfg(target_os = "linux")]
    let mut command = without_inherited_descriptors(&destination);
    #[cfg(not(target_os = "linux"))]
    let mut command = Command::new(&destination);
    spawn(command.env("APPIMAGE_SILENT_INSTALL", "true"))
}

/// `LinuxUpdater.runCommandWithSudoIfNeeded`: the desktop's sudo helper and how it takes the
/// shell command, as one argument (kdesudo, gksudo, beesu) or as `bash -c` arguments.
fn sudo_command(available: impl Fn(&str) -> bool, product: &str, script: &str) -> Vec<String> {
    let sudo = ["gksudo", "kdesudo", "pkexec", "beesu"].into_iter().find(|s| available(s)).unwrap_or("sudo");
    let unsafe_chars = ['"', '`', '$', '\\', '!', '\n', '\r', ';', '|', '&', '<', '>', '(', ')', '{', '}', '*', '?', '[', ']', '#', '~'];
    let comment = format!("{} would like to update", product.replace(unsafe_chars, ""));
    let mut command = vec![sudo.to_owned()];
    match sudo {
        "kdesudo" => command.extend(["--comment".to_owned(), comment, "-c".to_owned()]),
        "gksudo" => command.extend(["--message".to_owned(), comment]),
        "pkexec" => command.push("--disable-internal-agent".to_owned()),
        _ => {}
    }
    if matches!(sudo, "pkexec" | "sudo") {
        command.extend(["/bin/bash".to_owned(), "-c".to_owned(), script.to_owned()]);
    } else {
        command.push(format!("/bin/bash -c '{script}'"));
    }
    command
}

fn has_command(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
}

/// `DebUpdater.installWithCommandRunner`: `dpkg -i`, then `apt-get install -f -y` for missing
/// dependencies, as root through the desktop's sudo helper; then this binary starts again.
fn install_deb(file: &Path) -> Result<(), String> {
    let file = file.to_string_lossy().replace('\'', "");
    let escaped: String = file
        .chars()
        .flat_map(|c| match c {
            '\\' | '`' | '$' | '!' | '"' | ' ' | ';' | '|' | '&' | '(' | ')' | '<' | '>' => vec!['\\', c],
            '\n' | '\r' => vec![],
            c => vec![c],
        })
        .collect();
    let run = |args: &[&str]| -> Result<(), String> {
        // SAFETY: getuid has no preconditions.
        #[cfg(unix)]
        let root = unsafe { libc::getuid() } == 0;
        #[cfg(not(unix))]
        let root = false;
        let status = if root {
            Command::new(args[0]).args(&args[1..]).status()
        } else {
            let sudo = sudo_command(has_command, env!("T3_PRODUCT_NAME"), &args.join(" "));
            Command::new(&sudo[0]).args(&sudo[1..]).status()
        };
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("{} exited with {status}", args.join(" "))),
            Err(error) => Err(format!("{}: {error}", args[0])),
        }
    };
    if has_command("dpkg") {
        if let Err(error) = run(&["dpkg", "-i", &escaped]) {
            eprintln!("desktop-updater: {error}; fixing dependencies with apt-get");
            run(&["apt-get", "install", "-f", "-y"])?;
        }
    } else if has_command("apt") {
        run(&["apt", "install", "-y", "--allow-unauthenticated", "--allow-downgrades", "--allow-change-held-packages", &escaped])?;
    } else {
        return Err("Neither dpkg nor apt command found. Cannot install .deb package.".into());
    }
    let exe = super::package::exe().ok_or("no executable to relaunch")?;
    #[cfg(target_os = "linux")]
    return spawn(&mut without_inherited_descriptors(exe));
    #[cfg(not(target_os = "linux"))]
    spawn(&mut Command::new(exe))
}

/// Squirrel.Mac's swap: the zip's bundle replaces this one once the app has exited, signed by
/// the same identity when this one is signed, then opens.
fn install_mac(bundle: &Path, zip: &Path) -> Result<(), String> {
    let staging = zip.with_extension("staged");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let unzipped = Command::new("ditto").arg("-x").arg("-k").arg(zip).arg(&staging).status();
    if !unzipped.is_ok_and(|s| s.success()) {
        return Err(format!("ditto could not unpack {}", zip.display()));
    }
    let next = std::fs::read_dir(&staging)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|e| e == "app"))
        .ok_or("the update zip holds no .app")?;
    let requirement = Command::new("codesign")
        .args(["-d", "-r-"])
        .arg(bundle)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| {
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.lines().find_map(|line| line.strip_prefix("designated => ").map(str::to_owned))
        });
    if let Some(requirement) = requirement {
        let verified = Command::new("codesign")
            .args(["--verify", "--deep", "--strict", &format!("--test-requirement=={requirement}")])
            .arg(&next)
            .status();
        if !verified.is_ok_and(|s| s.success()) {
            return Err("the update's code signature does not match this app".into());
        }
    }
    let script = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done
old="$2.t3-old"; rm -rf "$old"
mv "$2" "$old" && mv "$3" "$2" && rm -rf "$old" || { [ -d "$old" ] && [ ! -d "$2" ] && mv "$old" "$2"; }
open "$2""#;
    spawn(
        Command::new("/bin/sh")
            .args(["-c", script, "sh"])
            .arg(std::process::id().to_string())
            .arg(bundle)
            .arg(&next),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_custom_appimage_name_and_replaces_a_versioned_one() {
        let downloaded = Path::new("/cache/pending/T3-Code-x86_64.AppImage");
        assert_eq!(appimage_destination(Path::new("/apps/T3-Code-x86_64.AppImage"), downloaded), Path::new("/apps/T3-Code-x86_64.AppImage"));
        assert_eq!(appimage_destination(Path::new("/apps/mine.AppImage"), downloaded), Path::new("/apps/mine.AppImage"));
        assert_eq!(appimage_destination(Path::new("/apps/T3-Code-0.1.12-x86_64.AppImage"), downloaded), Path::new("/apps/T3-Code-x86_64.AppImage"));
    }

    #[test]
    fn asks_the_desktops_sudo_helper_as_electron_updater_does() {
        let script = "dpkg -i /tmp/T3-Code-0.1.14-amd64.deb";
        assert_eq!(
            sudo_command(|s| s == "pkexec", "T3 Code (Beta)", script),
            ["pkexec", "--disable-internal-agent", "/bin/bash", "-c", script]
        );
        assert_eq!(
            sudo_command(|s| s == "kdesudo", "T3 Code (Beta)", script),
            ["kdesudo", "--comment", "T3 Code Beta would like to update", "-c", "/bin/bash -c 'dpkg -i /tmp/T3-Code-0.1.14-amd64.deb'"]
        );
        assert_eq!(sudo_command(|_| false, "T3 Code (Beta)", script), ["sudo", "/bin/bash", "-c", script]);
    }

    #[test]
    fn records_an_install_and_reports_it_when_the_version_did_not_change() {
        let _queue = QUEUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("t3-update-install-{}", uuid::Uuid::new_v4()));
        let pending = Pending { kind: Kind::Unmanaged, file: dir.join("x"), runtime: dir.clone() };
        schedule(pending, "1.0.0", "1.1.0");
        assert!(dir.join(RESTART_MARKER).exists());
        let marker: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(IN_PROGRESS_MARKER)).unwrap()).unwrap();
        assert_eq!(marker["expiresAt"].as_i64().unwrap() - marker["startedAt"].as_i64().unwrap(), IN_PROGRESS_TTL_MS);
        assert_eq!(not_applied_version(&dir, "1.0.0").as_deref(), Some("1.1.0"));
        assert_eq!(not_applied_version(&dir, "1.1.0"), None);
        assert!(!dir.join(INSTALL_RECORD).exists());
        cancel(&dir);
        assert!(!dir.join(RESTART_MARKER).exists());
        assert!(!run_pending());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
