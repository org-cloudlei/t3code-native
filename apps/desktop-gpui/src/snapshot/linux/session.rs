//! Desktop detection and portal-owned PNG reads (`linuxCaptureSession.ts`), and where this app's
//! Linux capture helpers live.

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const HYPRLAND_CAPTURE_ACTION: &str = "capture-window";
pub const NIRI_CAPTURE_PATH: &str = "/com/t3tools/SnapShot";
pub const NIRI_CAPTURE_INTERFACE: &str = "com.t3tools.SnapShot";
const MAX_PNG_BYTES: u64 = 32 * 1024 * 1024;
use crate::snapshot::image::PNG_HEADER;
pub const MAX_CAPTURE_WIDTH: u32 = 2_560;
pub const MAX_CAPTURE_HEIGHT: u32 = 1_600;

/// The live process environment, read per call: shell discovery can replace
/// `XDG_CURRENT_DESKTOP` after startup. Tests pass their own.
pub type Env = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub fn process_env() -> Env {
    Arc::new(|name| std::env::var(name).ok())
}

fn set(env: &Env, name: &str) -> bool {
    env(name).is_some_and(|value| !value.is_empty())
}

pub fn sandboxed(env: &Env) -> bool {
    set(env, "FLATPAK_ID") || set(env, "SNAP")
}

fn desktop_session(env: &Env, desktop: &str) -> bool {
    !sandboxed(env)
        && env("XDG_CURRENT_DESKTOP")
            .is_some_and(|value| value.split(':').any(|name| name.eq_ignore_ascii_case(desktop)))
}

pub fn is_gnome(env: &Env) -> bool {
    desktop_session(env, "gnome")
}

pub fn is_kde(env: &Env) -> bool {
    desktop_session(env, "kde")
}

pub fn is_hyprland(env: &Env) -> bool {
    desktop_session(env, "hyprland")
}

/// `niriSocketPath`: only a Niri session's own absolute socket.
pub fn niri_socket(env: &Env) -> Option<PathBuf> {
    if sandboxed(env) || !desktop_session(env, "niri") {
        return None;
    }
    env("NIRI_SOCKET")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// The desktop `XDG_CURRENT_DESKTOP` names, as setup shows it.
pub fn linux_desktop(env: &Env) -> Option<&'static str> {
    let value = env("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    value.split(':').find_map(|name| match name {
        "gnome" => Some("gnome"),
        "kde" => Some("kde"),
        "niri" => Some("niri"),
        "hyprland" => Some("hyprland"),
        _ => None,
    })
}

/// The application id the portal registers and the capture D-Bus names derive from
/// (`linuxDesktopEntryName` without `.desktop`).
pub fn app_id() -> &'static str {
    if cfg!(debug_assertions) {
        "com.t3tools.T3Code.Development"
    } else {
        "com.t3tools.T3Code"
    }
}

/// `niriCaptureBinding`.
pub fn niri_binding(app_id: &str) -> String {
    format!(
        "Ctrl+Shift+2 repeat=false {{ spawn \"gdbus\" \"call\" \"--session\" \"--dest\" \"{app_id}.SnapShot\" \"--object-path\" \"{NIRI_CAPTURE_PATH}\" \"--method\" \"{NIRI_CAPTURE_INTERFACE}.Capture\"; }}"
    )
}

/// `CaptureSetupRequiredError`: setup is unfinished; its message sends the user to Settings.
#[derive(Clone, Debug, PartialEq)]
pub struct SetupRequired(pub String);

impl std::fmt::Display for SetupRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} Open Settings → SnapShots to continue setup.", self.0)
    }
}

/// A capture backend's failure: a message for the user, or unfinished setup.
#[derive(Clone, Debug, PartialEq)]
pub enum CaptureError {
    Failed(String),
    SetupRequired(SetupRequired),
}

impl CaptureError {
    pub fn failed(message: impl Into<String>) -> Self {
        CaptureError::Failed(message.into())
    }

    pub fn message(&self) -> String {
        match self {
            CaptureError::Failed(message) => message.clone(),
            CaptureError::SetupRequired(setup) => setup.to_string(),
        }
    }
}

impl From<super::dbus::BusError> for CaptureError {
    fn from(error: super::dbus::BusError) -> Self {
        CaptureError::Failed(error.message)
    }
}

pub use crate::snapshot::image::fit_png;

/// `resizeLinuxCapture`.
pub fn resize_capture(png: Vec<u8>) -> Result<Vec<u8>, String> {
    if png.len() as u64 > MAX_PNG_BYTES || png.len() < 8 || png[..8] != PNG_HEADER {
        return Err("Invalid or oversized window screenshot.".into());
    }
    fit_png(png, (MAX_CAPTURE_WIDTH, MAX_CAPTURE_HEIGHT))
}

/// `readPortalPng`: a local file URL only, read through one bounded descriptor. The file is
/// the portal's or the compositor's; it is never removed.
pub fn read_portal_png(uri: &str) -> Result<Vec<u8>, String> {
    let url = url::Url::parse(uri).map_err(|_| "Invalid screenshot file.".to_owned())?;
    if url.scheme() != "file" || url.host().is_some_and(|h| h.to_string() != "localhost") {
        return Err("Invalid screenshot file.".into());
    }
    let path = url
        .to_file_path()
        .map_err(|_| "Invalid screenshot file.".to_owned())?;
    read_png_file(&path)
}

pub fn read_png_file(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_PNG_BYTES {
        return Err("Invalid screenshot file.".into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.by_ref()
        .take(meta.len())
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if (bytes.len() as u64) < meta.len() {
        return Err("Incomplete screenshot file.".into());
    }
    resize_capture(bytes)
}

/// Where bundled capture helpers are found: next to an installed app, else in the checkout.
pub fn bundled(relative_packaged: &str, relative_checkout: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("T3CODE_RESOURCES_DIR") {
        return PathBuf::from(dir).join(relative_packaged);
    }
    if let Some(resources) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("resources")))
        .filter(|dir| dir.join(relative_packaged).exists())
    {
        return resources.join(relative_packaged);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative_checkout)
}

/// `dirname(linuxApplicationsDir)`: the XDG data home.
pub fn data_home(env: &Env) -> PathBuf {
    env("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local").join("share"))
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

/// A private temporary directory, removed with its contents on drop unless kept.
pub struct TempDir {
    pub path: PathBuf,
    keep: bool,
}

impl TempDir {
    pub fn new(prefix: &str) -> std::io::Result<TempDir> {
        let path = std::env::temp_dir().join(format!("{prefix}{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(TempDir { path, keep: false })
    }

    /// Hands the directory's removal to someone else.
    pub fn keep(mut self) -> PathBuf {
        self.keep = true;
        self.path.clone()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn env(vars: &[(&str, &str)]) -> Env {
        let vars: Vec<(String, String)> =
            vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Arc::new(move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
    }

    /// A real PNG of the given size.
    pub fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn detects_unsandboxed_desktop_sessions() {
        assert!(is_kde(&env(&[("XDG_CURRENT_DESKTOP", "KDE")])));
        assert!(!is_kde(&env(&[("XDG_CURRENT_DESKTOP", "KDE"), ("FLATPAK_ID", "x")])));
        assert!(is_gnome(&env(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")])));
        assert!(is_hyprland(&env(&[("XDG_CURRENT_DESKTOP", "Hyprland")])));
        assert_eq!(niri_socket(&env(&[("NIRI_SOCKET", "/run/niri.sock")])), None);
        assert_eq!(
            niri_socket(&env(&[("XDG_CURRENT_DESKTOP", "niri"), ("NIRI_SOCKET", "/run/niri.sock")])),
            Some(PathBuf::from("/run/niri.sock"))
        );
        assert_eq!(
            niri_socket(&env(&[("XDG_CURRENT_DESKTOP", "niri"), ("NIRI_SOCKET", "niri.sock")])),
            None
        );
        assert_eq!(linux_desktop(&env(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")])), Some("gnome"));
    }

    #[test]
    fn reads_only_local_png_files_without_removing_them() {
        let dir = TempDir::new("t3-portal-test-").unwrap();
        let path = dir.path.join("image.png");
        let png = png(8, 6);
        std::fs::write(&path, &png).unwrap();
        let uri = url::Url::from_file_path(&path).unwrap().to_string();
        assert_eq!(read_portal_png(&uri).unwrap(), png);
        assert_eq!(read_portal_png(&uri).unwrap(), png);
        assert!(read_portal_png("https://example.com/image.png").is_err());
        assert!(read_portal_png("file://remote/image.png").is_err());
        std::fs::write(&path, "not a PNG").unwrap();
        assert!(read_portal_png(&uri).unwrap_err().contains("Invalid"));
    }

    #[test]
    fn scales_oversized_captures_to_fit() {
        let big = png(5_120, 1_600);
        let fitted = resize_capture(big).unwrap();
        assert_eq!(crate::snapshot::image::png_size(&fitted), Some((2_560, 800)));
        let small = png(800, 600);
        assert_eq!(resize_capture(small.clone()).unwrap(), small);
    }
}
