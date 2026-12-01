//! The unread badge (`setNotificationBadge` and the desktop shell's `notificationBadge.ts`): the
//! dock tile's label on macOS and the launcher entry's count on Linux, as Electron's
//! `app.setBadgeCount` sets them, and the red count overlay on the taskbar button on Windows.

use gpui_kit::*;

/// The desktop entry Electron names itself by on Linux (`resolveLinuxDesktopEntryName`).
#[cfg(any(target_os = "linux", test))]
const DESKTOP_ENTRY: &str = "com.t3tools.T3Code.desktop";

/// Where the badge goes: the window whose taskbar button shows it on Windows, and the session
/// bus worker on Linux.
pub(super) struct Badge {
    #[cfg(target_os = "windows")]
    window: Option<isize>,
    #[cfg(target_os = "linux")]
    launcher: Option<async_channel::Sender<usize>>,
}

impl Badge {
    pub fn new(window: &Window) -> Self {
        #[cfg(not(target_os = "windows"))]
        let _ = window;
        Self {
            #[cfg(target_os = "windows")]
            window: windows_overlay::hwnd(window),
            #[cfg(target_os = "linux")]
            launcher: None,
        }
    }

    pub fn set(&mut self, count: usize, cx: &App) {
        #[cfg(target_os = "macos")]
        {
            let _ = cx;
            set_dock_label(count);
        }
        #[cfg(target_os = "linux")]
        {
            // One worker sends every update in order, so a late clear never loses to a count.
            let sender = self.launcher.get_or_insert_with(|| {
                let (sender, receiver) = async_channel::unbounded();
                cx.background_spawn(launcher_entry(receiver)).detach();
                sender
            });
            let _ = sender.try_send(count);
        }
        #[cfg(target_os = "windows")]
        {
            let _ = cx;
            if let Some(hwnd) = self.window {
                windows_overlay::set(hwnd, count);
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn set_dock_label(count: usize) {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{MainThreadMarker, NSString};
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
    NSApplication::sharedApplication(main_thread)
        .dockTile()
        .setBadgeLabel(label.as_deref());
}

/// `unity_launcher_entry_set_count`: the `com.canonical.Unity.LauncherEntry` signal libunity
/// sends for Chromium, read by Unity, Ubuntu's dock and KDE's task manager.
#[cfg(target_os = "linux")]
async fn launcher_entry(updates: async_channel::Receiver<usize>) {
    use std::collections::HashMap;
    use zbus::zvariant::Value;
    if !unity_launcher_available() {
        return;
    }
    let Ok(connection) = zbus::Connection::session().await else {
        return;
    };
    let uri = format!("application://{DESKTOP_ENTRY}");
    let path = launcher_path(&uri);
    while let Ok(mut count) = updates.recv().await {
        while let Ok(newer) = updates.try_recv() {
            count = newer;
        }
        let properties = HashMap::from([
            ("count", Value::from(count as i64)),
            ("count-visible", Value::from(count > 0)),
        ]);
        let _ = connection
            .emit_signal(
                None::<&str>,
                path.as_str(),
                "com.canonical.Unity.LauncherEntry",
                "Update",
                &(uri.as_str(), properties),
            )
            .await;
    }
}

/// Chromium's `unity::IsRunning`, which gates Electron's `setBadgeCount`: a Unity or KDE session
/// (`GetDesktopEnvironment`) with libunity installed.
#[cfg(target_os = "linux")]
fn unity_launcher_available() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let session = std::env::var("DESKTOP_SESSION").unwrap_or_default();
    if !unity_or_kde(&desktop, &session) {
        return false;
    }
    ["libunity.so.4", "libunity.so.6", "libunity.so.9"].iter().any(|name| {
        let name = std::ffi::CString::new(*name).unwrap_or_default();
        // SAFETY: a NUL-terminated name; the handle is deliberately kept, as Chromium keeps it.
        !unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY) }.is_null()
    })
}

/// The first `XDG_CURRENT_DESKTOP` entry Chromium recognizes decides the desktop.
#[cfg(any(target_os = "linux", test))]
fn unity_or_kde(current_desktop: &str, desktop_session: &str) -> bool {
    const KNOWN: [&str; 9] = ["Unity", "Deepin", "GNOME", "X-Cinnamon", "KDE", "Pantheon", "XFCE", "UKUI", "LXQt"];
    match current_desktop.split(':').find(|entry| KNOWN.contains(entry)) {
        Some("Unity") => !desktop_session.contains("gnome-fallback"),
        Some("KDE") => true,
        _ => false,
    }
}

/// libunity's object path for an entry: its URI's `g_str_hash`.
#[cfg(any(target_os = "linux", test))]
fn launcher_path(uri: &str) -> String {
    let hash = uri
        .bytes()
        .fold(5381u32, |hash, byte| hash.wrapping_mul(33).wrapping_add(byte as u32));
    format!("/com/canonical/unity/launcherentry/{hash}")
}

/// The overlay the web draws on a canvas: a 64px red disc with the count, `9+` past nine.
#[cfg(any(target_os = "windows", test))]
fn overlay_svg(count: usize) -> String {
    let (text, size) = if count > 9 { ("9+".to_owned(), 30) } else { (count.to_string(), 40) };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><circle cx="32" cy="32" r="28" fill="#e5484d"/><text x="32" y="34" text-anchor="middle" dominant-baseline="central" font-family="Segoe UI, sans-serif" font-weight="600" font-size="{size}" fill="white">{text}</text></svg>"##
    )
}

/// The overlay as premultiplied RGBA, drawn with the faces in `fonts`.
#[cfg(any(target_os = "windows", test))]
fn overlay_pixels(count: usize, fonts: std::sync::Arc<resvg::usvg::fontdb::Database>) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let options = usvg::Options {
        fontdb: fonts,
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(&overlay_svg(count), &options).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(64, 64)?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    Some(pixmap.take())
}

/// `BrowserWindow.setOverlayIcon`. Not built on this port's CI; written against the `windows`
/// crate GPUI builds.
#[cfg(target_os = "windows")]
mod windows_overlay {
    use gpui_kit::Window;
    use std::sync::{Arc, OnceLock};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};
    use windows::core::HSTRING;

    pub fn hwnd(window: &Window) -> Option<isize> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        }
    }

    /// Segoe UI Semibold, the canvas's `600 … "Segoe UI"`, else the app's own faces.
    fn fonts() -> Arc<resvg::usvg::fontdb::Database> {
        static FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
        FONTS
            .get_or_init(|| {
                let mut db = resvg::usvg::fontdb::Database::new();
                let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
                let _ = db.load_font_file(format!(r"{windir}\Fonts\seguisb.ttf"));
                for font in crate::assets::FONTS {
                    db.load_font_data(font.to_vec());
                }
                db.set_sans_serif_family("Segoe UI");
                Arc::new(db)
            })
            .clone()
    }

    pub fn set(hwnd: isize, count: usize) {
        // SAFETY: plain Win32 calls on the window this process created; every handle made here
        // is released before returning.
        unsafe {
            let created: windows::core::Result<ITaskbarList3> =
                CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER);
            let Ok(taskbar) = created else {
                return;
            };
            if taskbar.HrInit().is_err() {
                return;
            }
            let hwnd = HWND(hwnd as *mut _);
            if count == 0 {
                let _ = taskbar.SetOverlayIcon(hwnd, HICON::default(), &HSTRING::new());
                return;
            }
            let Some(mut pixels) = super::overlay_pixels(count, fonts()) else {
                return;
            };
            // GDI wants BGRA.
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            let color = CreateBitmap(64, 64, 1, 32, Some(pixels.as_ptr().cast()));
            let mask = CreateBitmap(64, 64, 1, 1, None);
            let info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            };
            if let Ok(icon) = CreateIconIndirect(&info) {
                let description = HSTRING::from(format!("{count} threads with new notifications"));
                let _ = taskbar.SetOverlayIcon(hwnd, icon, &description);
                let _ = DestroyIcon(icon);
            }
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DESKTOP_ENTRY, launcher_path, overlay_pixels, overlay_svg, unity_or_kde};

    #[test]
    fn only_unity_and_kde_sessions_badge_as_in_electron() {
        assert!(unity_or_kde("Unity", "ubuntu"));
        assert!(unity_or_kde("KDE", "plasma"));
        assert!(!unity_or_kde("ubuntu:GNOME", "ubuntu"));
        assert!(!unity_or_kde("Unity", "gnome-fallback"));
        assert!(!unity_or_kde("GNOME:Unity", ""));
        assert!(!unity_or_kde("", ""));
    }

    #[test]
    fn the_launcher_entry_is_electrons() {
        let uri = format!("application://{DESKTOP_ENTRY}");
        assert_eq!(uri, "application://com.t3tools.T3Code.desktop");
        let path = launcher_path(&uri);
        assert!(path.starts_with("/com/canonical/unity/launcherentry/"));
        assert!(path.rsplit('/').next().unwrap().parse::<u32>().is_ok());
    }

    #[test]
    fn the_overlay_caps_at_nine() {
        assert!(overlay_svg(3).contains(r#"font-size="40" fill="white">3<"#));
        assert!(overlay_svg(12).contains(r#"font-size="30" fill="white">9+<"#));
    }

    #[test]
    fn the_overlay_is_a_red_disc_with_white_text() {
        let mut db = resvg::usvg::fontdb::Database::new();
        for font in crate::assets::FONTS {
            db.load_font_data(font.to_vec());
        }
        db.set_sans_serif_family("Inter");
        let pixels = overlay_pixels(7, std::sync::Arc::new(db)).unwrap();
        let at = |x: usize, y: usize| &pixels[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4];
        assert_eq!(at(0, 0), [0, 0, 0, 0]);
        assert_eq!(at(32, 7), [0xe5, 0x48, 0x4d, 0xff]);
        let white = pixels.as_chunks::<4>().0.iter().filter(|p| p.iter().all(|c| *c > 0xf0)).count();
        assert!(white > 20, "the count draws in white: {white}");
    }
}
