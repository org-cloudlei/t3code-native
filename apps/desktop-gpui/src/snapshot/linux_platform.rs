//! Capture on Linux: Wayland only, through the desktop's backend; accessibility over AT-SPI.

use super::accessibility::Request;
use super::config::ShortcutConfig;
use super::helper::{self, AccessibilityRead, Pool};
use super::linux::capture::{self, Connect};
use super::linux::session::{self, Env};
use super::linux::{exec, gnome, hyprland, kde};
use super::service::{ActiveWindow, Os, Platform, Registration, Trigger};
use super::shortcut::Modifier;
use super::state::{Availability, MacPermissions, Mode, SetupAction};
use crate::model::keybindings::Shortcut;
use futures_lite::future::Boxed as BoxFuture;
use std::path::PathBuf;
use std::sync::Arc;

/// The Linux desktop's capture backends and where their helpers live.
pub struct Linux {
    pub env: Env,
    pub connect: Connect,
    pub kde: Arc<kde::Kde>,
    pub hyprland: Arc<hyprland::Hyprland>,
    pub gnome: gnome::Paths,
    pub config: ShortcutConfig,
    pub home: PathBuf,
    pub app_id: String,
}

impl Linux {
    pub fn system() -> Linux {
        let env = session::process_env();
        let data_home = session::data_home(&env);
        let exec = exec::system();
        Linux {
            kde: Arc::new(kde::Kde::system(kde::Paths {
                bundle: session::bundled(
                    &format!("kde-capture/{}", kde::EXECUTABLE),
                    &format!("../../native/kde-snap-shot/target/release/{}", kde::EXECUTABLE),
                ),
                data_home: data_home.clone(),
            })),
            hyprland: Arc::new(hyprland::Hyprland::system(hyprland::Paths {
                bundle: session::bundled(
                    &format!("hyprland-capture/{}", hyprland::EXECUTABLE),
                    &format!("../../native/hyprland-snap-shot/target/release/{}", hyprland::EXECUTABLE),
                ),
                data_home: data_home.clone(),
            })),
            gnome: gnome::Paths {
                bundle: session::bundled("gnome-extension", "../desktop/gnome-extension"),
                data_home,
            },
            config: ShortcutConfig::system(session::home(), exec),
            home: session::home(),
            app_id: session::app_id().into(),
            connect: capture::session_bus(),
            env,
        }
    }
}

pub struct LinuxPlatform {
    linux: Linux,
    accessibility: Pool,
}

impl LinuxPlatform {
    pub fn new(linux: Linux) -> Self {
        LinuxPlatform {
            linux,
            accessibility: Pool::new(helper::Kind::Accessibility, Arc::new(helper::SelfSpawner)),
        }
    }
}

impl Platform for LinuxPlatform {
    fn os(&self) -> Os {
        Os::Linux
    }

    fn mode(&self) -> Mode {
        let env = self.linux.env.clone();
        if super::shortcut::is_wayland_session(&move |name| env(name)) {
            Mode::Portal
        } else {
            Mode::Unavailable
        }
    }

    fn animations_allowed(&self) -> bool {
        true
    }

    fn active_window(&self) -> BoxFuture<Result<Option<ActiveWindow>, String>> {
        Box::pin(async { Ok(None) })
    }

    fn capture_window(&self, _: ActiveWindow, _: (u32, u32), _: PathBuf) -> BoxFuture<Result<(Vec<u8>, bool), String>> {
        Box::pin(async { Err("Direct capture is not available on Linux.".into()) })
    }

    fn app_icon(&self, _: Option<ActiveWindow>) -> BoxFuture<Option<String>> {
        Box::pin(async { None })
    }

    fn read_accessibility(&self, request: Request) -> AccessibilityRead {
        helper::read_accessibility(&self.accessibility, &request)
    }

    fn warm(&self, accessibility: bool, _: bool) {
        if accessibility {
            self.accessibility.warm();
        } else {
            self.accessibility.cool();
        }
    }

    fn register_chord(&self, _: &Shortcut, _: Trigger) -> Option<Box<dyn Registration>> {
        None
    }

    fn probe_chord(&self, _: &Shortcut) -> Availability {
        Availability::no("The system could not register this shortcut.")
    }

    fn start_pair(&self, _: Modifier, _: Trigger, _: Trigger) -> BoxFuture<Result<Box<dyn Registration>, String>> {
        Box::pin(async { Err("Modifier pairs are not available here.".into()) })
    }

    fn mac_permissions(&self) -> MacPermissions {
        MacPermissions::default()
    }

    fn request_mac_permissions(&self, _: bool) -> BoxFuture<Option<String>> {
        Box::pin(async { None })
    }

    fn mac_setup(&self, _: SetupAction) -> BoxFuture<Result<(), String>> {
        Box::pin(async { Err("Test capture requires macOS.".into()) })
    }

    fn close(&self) {
        self.accessibility.close();
    }

    fn linux(&self) -> Option<&Linux> {
        Some(&self.linux)
    }
}
