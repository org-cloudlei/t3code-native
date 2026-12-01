//! `DesktopSnapShotState` and its parts (`packages/contracts/src/ipc.ts`): what Settings and the
//! setup dialog read about capture on this desktop.

use super::shortcut::SnapShotShortcut;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Direct,
    Portal,
    #[default]
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    ScreenshotPortal,
    GnomeExtension,
    Niri,
    Kde,
    Hyprland,
    Picker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxDesktop {
    Gnome,
    Kde,
    Niri,
    Hyprland,
}

impl LinuxDesktop {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "gnome" => Some(Self::Gnome),
            "kde" => Some(Self::Kde),
            "niri" => Some(Self::Niri),
            "hyprland" => Some(Self::Hyprland),
            _ => None,
        }
    }
}

/// `DesktopCaptureExtensionState.status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionStatus {
    NotInstalled,
    Disabled,
    Enabled,
    RestartRequired,
    UpdateRequired,
    ExtensionsDisabled,
    Unsupported,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionState {
    pub status: ExtensionStatus,
    pub message: String,
}

/// `DesktopCaptureHelperState.status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelperStatus {
    NotInstalled,
    UpdateRequired,
    Ready,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperState {
    pub status: HelperStatus,
    pub message: String,
    pub feedback_available: Option<bool>,
}

impl HelperState {
    pub fn new(status: HelperStatus, message: impl Into<String>) -> Self {
        HelperState {
            status,
            message: message.into(),
            feedback_available: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MacPermissions {
    pub screen_recording: bool,
    pub accessibility: bool,
}

/// `DesktopSnapShotState`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub mode: Mode,
    pub windows: bool,
    pub linux_desktop: Option<LinuxDesktop>,
    pub linux_backend: Option<Backend>,
    pub linux_feedback_available: Option<bool>,
    pub shortcut: SnapShotShortcut,
    pub shortcut_registered: bool,
    pub shortcut_pending: Option<bool>,
    pub shortcut_can_retry: Option<bool>,
    pub shortcut_label: Option<String>,
    pub shortcut_message: Option<String>,
    pub shortcut_binding: Option<String>,
    pub shortcut_config_path: Option<String>,
    pub shortcut_action_registered: Option<bool>,
    pub gnome_extension: Option<ExtensionState>,
    pub kde_helper: Option<HelperState>,
    pub hyprland_helper: Option<HelperState>,
    pub mac_permissions: Option<MacPermissions>,
    pub shortcut_verified: Option<bool>,
    pub message: Option<String>,
}

/// `DesktopSnapShotShortcutAvailability`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Availability {
    pub available: bool,
    pub message: Option<String>,
}

impl Availability {
    pub fn yes(message: Option<String>) -> Self {
        Availability {
            available: true,
            message,
        }
    }

    pub fn no(message: impl Into<String>) -> Self {
        Availability {
            available: false,
            message: Some(message.into()),
        }
    }
}

/// `DesktopSnapShotSetupAction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupAction {
    InstallExtension,
    EnableExtension,
    DisableExtension,
    InstallKdeHelper,
    RemoveKdeHelper,
    InstallHyprlandHelper,
    RemoveHyprlandHelper,
    TestMacCapture,
    AllowScreenRecording,
    AllowAccessibility,
    RetryShortcut,
}

/// `DesktopCaptureConfigRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigRequest {
    pub install: bool,
    pub shortcut: Option<String>,
}

/// `DesktopCaptureConfigPreview`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigPreview {
    pub id: String,
    pub path: String,
    pub resolved_path: String,
    pub before: String,
    pub after: String,
    pub shortcut: String,
    pub install: bool,
}

/// `DesktopCaptureConfigApplied`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigApplied {
    pub backup_path: Option<String>,
    pub warning: Option<String>,
}

/// `DesktopSnapShotEvent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Requested(String),
    Started(String),
    Ready(String),
    Failed(Option<String>),
    ShortcutChanged,
}
