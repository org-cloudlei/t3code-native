//! What Settings and the setup dialog say about capture (`SnapShotSettings.logic.ts`,
//! `SnapShotSetupDialog.logic.ts`).

use crate::i18n::{t, t_with};
use crate::snapshot::state::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Access,
    Shortcut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupBackend {
    Direct,
    Niri,
    Kde,
    Hyprland,
    Portal,
    Picker,
    Gnome,
}

/// `captureSetupBackend`.
pub fn backend(state: &State) -> SetupBackend {
    if state.mode != Mode::Portal {
        return SetupBackend::Direct;
    }
    match state.linux_backend {
        Some(Backend::Niri) => SetupBackend::Niri,
        Some(Backend::Kde) => SetupBackend::Kde,
        Some(Backend::Hyprland) => SetupBackend::Hyprland,
        Some(Backend::ScreenshotPortal) => SetupBackend::Portal,
        Some(Backend::Picker)
            if state
                .gnome_extension
                .as_ref()
                .is_some_and(|e| e.status == ExtensionStatus::Unsupported) =>
        {
            SetupBackend::Picker
        }
        Some(Backend::GnomeExtension) => SetupBackend::Gnome,
        _ if state.gnome_extension.is_some() => SetupBackend::Gnome,
        _ => SetupBackend::Picker,
    }
}

/// `captureSetupDesktopName`.
pub fn desktop_name(state: &State) -> Option<&'static str> {
    if state.mode != Mode::Portal {
        return None;
    }
    let desktop = state.linux_desktop.or(match backend(state) {
        SetupBackend::Gnome => Some(LinuxDesktop::Gnome),
        SetupBackend::Kde => Some(LinuxDesktop::Kde),
        SetupBackend::Niri => Some(LinuxDesktop::Niri),
        SetupBackend::Hyprland => Some(LinuxDesktop::Hyprland),
        _ => None,
    });
    desktop.map(|desktop| match desktop {
        LinuxDesktop::Gnome => "GNOME",
        LinuxDesktop::Kde => "KDE Plasma",
        LinuxDesktop::Niri => "Niri",
        LinuxDesktop::Hyprland => "Hyprland",
    })
}

fn helper_status(helper: &Option<HelperState>) -> Option<HelperStatus> {
    helper.as_ref().map(|h| h.status)
}

/// `captureSetupAccessReady`.
pub fn access_ready(state: &State) -> bool {
    if state.mode == Mode::Unavailable || state.message.is_some() {
        return false;
    }
    match backend(state) {
        SetupBackend::Gnome => {
            state.gnome_extension.as_ref().is_some_and(|e| e.status == ExtensionStatus::Enabled)
                && state.linux_backend == Some(Backend::GnomeExtension)
        }
        SetupBackend::Kde => helper_status(&state.kde_helper) == Some(HelperStatus::Ready),
        SetupBackend::Hyprland => helper_status(&state.hyprland_helper) == Some(HelperStatus::Ready),
        _ => true,
    }
}

/// `captureSetupMacPermissionsReady`.
pub fn mac_permissions_ready(state: &State, include_accessibility: bool) -> bool {
    state
        .mac_permissions
        .is_none_or(|p| p.screen_recording && (!include_accessibility || p.accessibility))
}

/// `captureSetupCheckMessage`.
pub fn check_message(state: &State) -> String {
    let backend = backend(state);
    let errored = |helper: &Option<HelperState>| helper_status(helper) == Some(HelperStatus::Error);
    if state.message.is_some()
        || (backend == SetupBackend::Gnome
            && state.gnome_extension.as_ref().is_some_and(|e| e.status == ExtensionStatus::Error))
        || (backend == SetupBackend::Kde && errored(&state.kde_helper))
        || (backend == SetupBackend::Hyprland && errored(&state.hyprland_helper))
    {
        return t("Still unable to check access. See Advanced for help.");
    }
    if backend == SetupBackend::Picker {
        return t("Ready. You'll choose a window each time.");
    }
    if backend == SetupBackend::Gnome
        && state.gnome_extension.as_ref().is_some_and(|e| e.status == ExtensionStatus::RestartRequired)
    {
        return t("Still waiting for you to sign out and back in.");
    }
    if access_ready(state) {
        t("Ready. Continue to choose your shortcut.")
    } else {
        t("Not ready yet. Finish the step above.")
    }
}

/// `captureSetupShortcutReady`.
pub fn shortcut_ready(state: &State, unsaved: bool) -> bool {
    if unsaved || !access_ready(state) {
        return false;
    }
    match state.linux_backend {
        Some(Backend::Hyprland) => state.shortcut_action_registered == Some(true),
        Some(Backend::Niri) => state.shortcut_binding.is_some(),
        _ => state.shortcut_registered || state.shortcut_pending == Some(true),
    }
}

/// `captureSetupInitialStep`; `None` resumes where setup left off.
pub fn initial_step(state: &State, requested: Option<Step>) -> Step {
    if !access_ready(state) {
        return Step::Access;
    }
    match requested {
        Some(step) => step,
        // Disabled backends have not checked permissions; pickers need an explanation.
        None if (state.mode == Mode::Direct && !state.shortcut_registered)
            || backend(state) == SetupBackend::Picker =>
        {
            Step::Access
        }
        None => Step::Shortcut,
    }
}

/// `captureSetupShouldDisableOnClose`.
pub fn disable_on_close(was_enabled: bool, completed: bool) -> bool {
    !was_enabled && !completed
}

/// `snapShotStatus`.
pub fn status(state: Option<&State>, enabled: bool) -> String {
    let Some(state) = state else {
        return t("Checking snapshots…");
    };
    if state.mode == Mode::Unavailable {
        return state.message.clone().unwrap_or_else(|| t("Not supported on this platform."));
    }
    if !enabled {
        return t("Turn this on to set up snapshots.");
    }
    setup_summary(state, enabled)
}

/// `snapShotSetupSummary`.
pub fn setup_summary(state: &State, enabled: bool) -> String {
    if state.message.is_some() {
        return t("Capture needs attention");
    }
    let helper_summary = |helper: &Option<HelperState>| {
        if helper_status(helper) == Some(HelperStatus::Error) {
            t("Check capture access in setup")
        } else {
            t("Install the capture helper to continue")
        }
    };
    if state.linux_backend == Some(Backend::Hyprland)
        && helper_status(&state.hyprland_helper) != Some(HelperStatus::Ready)
    {
        return helper_summary(&state.hyprland_helper);
    }
    let backend = backend(state);
    if backend == SetupBackend::Gnome
        && state.gnome_extension.as_ref().map(|e| e.status) != Some(ExtensionStatus::Enabled)
    {
        return t("Set up active-window snapshots");
    }
    if backend == SetupBackend::Kde && helper_status(&state.kde_helper) != Some(HelperStatus::Ready) {
        return helper_summary(&state.kde_helper);
    }
    if backend == SetupBackend::Picker {
        return t("Manual capture only. You'll choose a window each time");
    }
    if !enabled {
        return t("Enable capture to continue");
    }
    if state.shortcut_pending == Some(true) {
        return if state.linux_backend == Some(Backend::Hyprland) {
            t("Connecting your shortcut…")
        } else {
            t("Waiting for shortcut permission")
        };
    }
    if state.shortcut_verified == Some(true) {
        return t("Ready to capture");
    }
    if (state.linux_backend == Some(Backend::Niri) && state.shortcut_binding.is_some())
        || (state.linux_backend == Some(Backend::Hyprland) && state.shortcut_action_registered == Some(true))
    {
        return t("Use your shortcut from another app");
    }
    if state.shortcut_registered {
        return if state.shortcut_label.is_some() {
            t("Ready to capture")
        } else {
            t("Shortcut saved")
        };
    }
    t("Finish shortcut setup")
}

/// `snapShotShortcutStatus`.
pub fn shortcut_status(state: Option<&State>) -> Option<String> {
    let state = state?;
    if state.linux_backend == Some(Backend::Hyprland) {
        return state.shortcut_message.clone();
    }
    if state.shortcut_pending == Some(true) {
        return Some(t("Approve the shortcut permission prompt to continue."));
    }
    if state.shortcut_registered {
        return (state.mode != Mode::Portal).then(|| t("Shortcut saved."));
    }
    state.shortcut_message.clone()
}

/// `snapShotSetupButtonLabel`.
pub fn setup_button_label(state: Option<&State>) -> String {
    let Some(state) = state else {
        return t("Continue setup");
    };
    if access_ready(state) {
        return t("Manage capture");
    }
    match desktop_name(state) {
        Some(desktop) => t_with("Set up {desktop} capture", &[("desktop", desktop)]),
        None => t("Continue setup"),
    }
}

/// `snapShotSetupComplete`.
pub fn setup_complete(state: Option<&State>, include_accessibility: bool) -> bool {
    let Some(state) = state else { return false };
    if state.windows {
        return true;
    }
    state.mac_permissions.is_some()
        && access_ready(state)
        && mac_permissions_ready(state, include_accessibility)
        && state.shortcut_registered
}

/// `snapShotFeedbackUnavailableMessage`.
pub fn feedback_unavailable(state: Option<&State>) -> Option<String> {
    let state = state?;
    if state.mode != Mode::Portal || state.linux_feedback_available == Some(true) {
        return None;
    }
    let helper = |helper: &Option<HelperState>| {
        if helper_status(helper) == Some(HelperStatus::Ready) {
            t("Capture effects aren't available on this desktop.")
        } else {
            t("Install or update the capture helper to enable effects.")
        }
    };
    Some(match state.linux_backend {
        Some(Backend::Hyprland) => helper(&state.hyprland_helper),
        Some(Backend::Niri) => t("Capture effects aren't available on Niri."),
        Some(Backend::Kde) => helper(&state.kde_helper),
        Some(Backend::GnomeExtension) => {
            t("Update the GNOME extension, then sign out and back in to enable effects.")
        }
        _ if backend(state) == SetupBackend::Gnome => t("Finish extension setup to enable effects."),
        _ => t("Capture effects aren't available on this desktop."),
    })
}

/// `snapShotDescription`.
pub fn description(state: Option<&State>) -> String {
    if state.is_some_and(|s| s.mode == Mode::Portal && backend(s) == SetupBackend::Picker) {
        t("Automatic capture isn't available here. Choose a window instead.")
    } else {
        t("Capture a window and attach it to your current draft.")
    }
}

/// `snapShotAccessibilityUnavailableMessage`.
pub fn accessibility_unavailable(state: Option<&State>) -> Option<String> {
    let state = state?;
    (state.mode == Mode::Portal
        && matches!(state.linux_backend, Some(Backend::Picker | Backend::ScreenshotPortal)))
    .then(|| t("This desktop only provides a screenshot."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gnome() -> State {
        State {
            mode: Mode::Portal,
            linux_backend: Some(Backend::GnomeExtension),
            shortcut_registered: true,
            shortcut_message: Some("Requested".into()),
            shortcut_verified: Some(false),
            gnome_extension: Some(ExtensionState {
                status: ExtensionStatus::Enabled,
                message: "Running".into(),
            }),
            ..State::default()
        }
    }

    fn extension(status: ExtensionStatus) -> Option<ExtensionState> {
        Some(ExtensionState {
            status,
            message: "Needs setup".into(),
        })
    }

    fn helper(status: HelperStatus) -> Option<HelperState> {
        Some(HelperState::new(status, "Needs setup"))
    }

    #[test]
    fn waits_for_opt_in_before_presenting_setup_requirements() {
        for backend in [Backend::GnomeExtension, Backend::Picker] {
            let state = State {
                mode: Mode::Portal,
                linux_backend: Some(backend),
                shortcut_message: Some("Shortcut permission needed".into()),
                message: Some("Capture needs attention".into()),
                gnome_extension: extension(ExtensionStatus::NotInstalled),
                ..State::default()
            };
            assert_eq!(status(Some(&state), false), "Turn this on to set up snapshots.");
            assert_eq!(status(Some(&state), true), "Capture needs attention");
        }
    }

    #[test]
    fn distinguishes_saved_shortcuts_from_observed_delivery() {
        let state = gnome();
        assert_eq!(setup_summary(&state, true), "Shortcut saved");
        assert_eq!(setup_button_label(Some(&state)), "Manage capture");
        let verified = State {
            shortcut_verified: Some(true),
            ..gnome()
        };
        assert_eq!(setup_summary(&verified, true), "Ready to capture");
        assert_eq!(setup_button_label(Some(&verified)), "Manage capture");
        assert_eq!(
            setup_button_label(Some(&State {
                shortcut_registered: false,
                ..gnome()
            })),
            "Manage capture"
        );
        assert_eq!(
            setup_button_label(Some(&State {
                gnome_extension: extension(ExtensionStatus::Disabled),
                ..gnome()
            })),
            "Set up GNOME capture"
        );
        assert!(setup_summary(&verified, false).contains("Enable capture"));
        assert_eq!(
            setup_summary(
                &State {
                    gnome_extension: extension(ExtensionStatus::RestartRequired),
                    ..verified.clone()
                },
                true
            ),
            "Set up active-window snapshots"
        );
        assert_eq!(
            setup_summary(
                &State {
                    linux_backend: Some(Backend::Niri),
                    gnome_extension: None,
                    shortcut_registered: false,
                    ..gnome()
                },
                true
            ),
            "Finish shortcut setup"
        );
        assert_eq!(
            setup_summary(
                &State {
                    linux_backend: Some(Backend::Picker),
                    gnome_extension: None,
                    ..verified.clone()
                },
                true
            ),
            "Manual capture only. You'll choose a window each time"
        );
        assert_eq!(
            setup_summary(
                &State {
                    linux_backend: Some(Backend::ScreenshotPortal),
                    gnome_extension: extension(ExtensionStatus::NotInstalled),
                    ..verified
                },
                true
            ),
            "Ready to capture"
        );
    }

    #[test]
    fn reports_pending_denied_and_assigned_shortcuts() {
        let state = State {
            mode: Mode::Portal,
            linux_backend: Some(Backend::ScreenshotPortal),
            shortcut_pending: Some(true),
            ..State::default()
        };
        assert!(status(Some(&state), true).contains("Waiting for shortcut permission"));
        assert!(shortcut_status(Some(&state)).unwrap().contains("Approve the shortcut permission prompt"));
        let denied = State {
            shortcut_pending: Some(false),
            shortcut_message: Some("Permission wasn't granted".into()),
            ..state
        };
        assert_eq!(shortcut_status(Some(&denied)).as_deref(), Some("Permission wasn't granted"));
        let approved = State {
            shortcut_registered: true,
            shortcut_label: Some("Press <Shift><Control>2".into()),
            shortcut_message: Some("Desktop shortcut: Press <Shift><Control>2".into()),
            ..denied
        };
        assert_eq!(status(Some(&approved), true), "Ready to capture");
        assert_eq!(shortcut_status(Some(&approved)), None);
        assert!(
            shortcut_status(Some(&State {
                shortcut_pending: Some(true),
                ..approved.clone()
            }))
            .unwrap()
            .contains("Approve")
        );
        assert_eq!(
            shortcut_status(Some(&State {
                shortcut_registered: false,
                shortcut_message: Some("Permission wasn't granted".into()),
                ..approved
            }))
            .as_deref(),
            Some("Permission wasn't granted")
        );
    }

    #[test]
    fn hides_macos_setup_only_while_everything_is_in_place() {
        let ready = State {
            mode: Mode::Direct,
            shortcut_registered: true,
            mac_permissions: Some(MacPermissions {
                screen_recording: true,
                accessibility: true,
            }),
            ..State::default()
        };
        assert!(setup_complete(Some(&ready), true));
        assert!(!setup_complete(
            Some(&State {
                mac_permissions: None,
                ..ready.clone()
            }),
            true
        ));
        assert!(!setup_complete(
            Some(&State {
                shortcut_registered: false,
                ..ready.clone()
            }),
            true
        ));
        let revoked = State {
            mac_permissions: Some(MacPermissions {
                screen_recording: true,
                accessibility: false,
            }),
            message: Some("Allow Accessibility in System Settings, then restart T3 Code.".into()),
            ..ready.clone()
        };
        assert!(!setup_complete(Some(&revoked), true));
        assert_eq!(status(Some(&revoked), true), "Capture needs attention");
        assert_eq!(setup_button_label(Some(&revoked)), "Continue setup");
        assert!(setup_complete(
            Some(&State {
                message: None,
                ..revoked
            }),
            false
        ));
        assert!(setup_complete(
            Some(&State {
                windows: true,
                mac_permissions: None,
                shortcut_registered: false,
                ..ready
            }),
            true
        ));
    }

    #[test]
    fn derives_hyprland_setup_from_its_helper_and_action() {
        let state = State {
            linux_backend: Some(Backend::Hyprland),
            linux_desktop: Some(LinuxDesktop::Hyprland),
            shortcut_registered: false,
            hyprland_helper: helper(HelperStatus::NotInstalled),
            ..gnome()
        };
        assert_eq!(backend(&state), SetupBackend::Hyprland);
        assert_eq!(desktop_name(&state), Some("Hyprland"));
        assert!(!access_ready(&state));
        assert_eq!(initial_step(&state, None), Step::Access);
        let installed = State {
            hyprland_helper: helper(HelperStatus::Ready),
            ..state
        };
        assert_eq!(initial_step(&installed, None), Step::Shortcut);
        assert!(!shortcut_ready(&installed, false));
        assert!(!shortcut_ready(
            &State {
                shortcut_pending: Some(true),
                ..installed.clone()
            },
            false
        ));
        assert!(shortcut_ready(
            &State {
                shortcut_action_registered: Some(true),
                ..installed.clone()
            },
            false
        ));
        assert!(!access_ready(&State {
            message: Some("Check access".into()),
            ..installed
        }));
    }

    #[test]
    fn keeps_unready_gnome_setup_on_the_access_step() {
        for status in [ExtensionStatus::Disabled, ExtensionStatus::Error] {
            let state = State {
                shortcut_verified: Some(true),
                gnome_extension: extension(status),
                ..gnome()
            };
            assert_eq!(initial_step(&state, None), Step::Access);
            assert_eq!(initial_step(&state, Some(Step::Shortcut)), Step::Access);
            assert!(!access_ready(&state));
            assert!(!shortcut_ready(&state, false));
        }
        assert!(!access_ready(&State {
            linux_backend: Some(Backend::Picker),
            ..gnome()
        }));
        assert!(access_ready(&gnome()));
    }

    #[test]
    fn resumes_from_real_state() {
        assert_eq!(
            initial_step(
                &State {
                    gnome_extension: extension(ExtensionStatus::Disabled),
                    ..gnome()
                },
                None
            ),
            Step::Access
        );
        assert_eq!(
            initial_step(
                &State {
                    shortcut_registered: false,
                    ..gnome()
                },
                None
            ),
            Step::Shortcut
        );
        assert_eq!(initial_step(&gnome(), None), Step::Shortcut);
        assert_eq!(
            initial_step(
                &State {
                    mode: Mode::Direct,
                    linux_backend: None,
                    gnome_extension: None,
                    shortcut_registered: false,
                    ..gnome()
                },
                None
            ),
            Step::Access
        );
    }

    #[test]
    fn offers_manual_capture_on_unsupported_gnome() {
        let state = State {
            linux_backend: Some(Backend::Picker),
            gnome_extension: extension(ExtensionStatus::Unsupported),
            ..gnome()
        };
        assert_eq!(backend(&state), SetupBackend::Picker);
        assert!(access_ready(&state));
        assert_eq!(initial_step(&state, None), Step::Access);
        assert!(check_message(&state).contains("choose a window each time"));
    }

    #[test]
    fn requires_kde_helper_access() {
        for status in [HelperStatus::NotInstalled, HelperStatus::Error] {
            let state = State {
                linux_backend: Some(Backend::Kde),
                gnome_extension: None,
                kde_helper: helper(status),
                shortcut_verified: Some(true),
                ..gnome()
            };
            assert_eq!(backend(&state), SetupBackend::Kde);
            assert!(!access_ready(&state));
            assert_eq!(initial_step(&state, Some(Step::Shortcut)), Step::Access);
            assert!(!shortcut_ready(&state, false));
        }
        let ready = State {
            linux_backend: Some(Backend::Kde),
            gnome_extension: None,
            kde_helper: helper(HelperStatus::Ready),
            ..gnome()
        };
        assert!(access_ready(&ready));
        assert_eq!(initial_step(&ready, None), Step::Shortcut);
        assert_eq!(
            initial_step(
                &State {
                    shortcut_registered: false,
                    ..ready
                },
                None
            ),
            Step::Shortcut
        );
    }

    #[test]
    fn reports_checks_honestly() {
        assert!(check_message(&State {
            message: Some("Desktop disconnected".into()),
            ..gnome()
        })
        .contains("Still unable to check access"));
        assert!(check_message(&State {
            gnome_extension: extension(ExtensionStatus::Error),
            ..gnome()
        })
        .contains("Still unable to check access"));
        let portal = State {
            linux_backend: Some(Backend::ScreenshotPortal),
            gnome_extension: extension(ExtensionStatus::NotInstalled),
            ..gnome()
        };
        assert_eq!(backend(&portal), SetupBackend::Portal);
        assert!(access_ready(&portal));
        assert_eq!(initial_step(&portal, None), Step::Shortcut);
        assert_eq!(
            check_message(&State {
                gnome_extension: extension(ExtensionStatus::Error),
                ..portal
            }),
            "Ready. Continue to choose your shortcut."
        );
        for active in [Backend::Kde, Backend::Hyprland] {
            let state = State {
                linux_backend: Some(active),
                kde_helper: helper(if active == Backend::Kde { HelperStatus::Ready } else { HelperStatus::Error }),
                hyprland_helper: helper(if active == Backend::Hyprland {
                    HelperStatus::Ready
                } else {
                    HelperStatus::Error
                }),
                ..gnome()
            };
            assert!(access_ready(&state));
            assert_eq!(check_message(&state), "Ready. Continue to choose your shortcut.");
        }
    }

    #[test]
    fn niri_finishes_with_instructions_without_claiming_verification() {
        let niri = State {
            linux_backend: Some(Backend::Niri),
            gnome_extension: None,
            shortcut_registered: false,
            ..gnome()
        };
        assert_eq!(backend(&niri), SetupBackend::Niri);
        assert!(access_ready(&niri));
        assert!(!shortcut_ready(&niri, false));
        let endpoint = State {
            shortcut_binding: Some("Ctrl+Shift+2 { spawn ...; }".into()),
            ..niri
        };
        assert_eq!(initial_step(&endpoint, None), Step::Shortcut);
        assert!(shortcut_ready(&endpoint, false));
    }

    #[test]
    fn gates_finishing_on_saved_and_granted_shortcuts() {
        assert!(!shortcut_ready(&gnome(), true));
        assert!(shortcut_ready(&gnome(), false));
        assert!(!shortcut_ready(
            &State {
                shortcut_registered: false,
                ..gnome()
            },
            false
        ));
        let pending = State {
            shortcut_registered: false,
            shortcut_pending: Some(true),
            ..gnome()
        };
        assert!(shortcut_ready(&pending, false));
        assert!(!shortcut_ready(&pending, true));
        assert!(!shortcut_ready(
            &State {
                shortcut_pending: Some(false),
                ..pending
            },
            false
        ));
        assert!(!shortcut_ready(
            &State {
                shortcut_verified: Some(true),
                message: Some("Desktop disconnected".into()),
                ..gnome()
            },
            false
        ));
        assert!(!access_ready(&State {
            mode: Mode::Unavailable,
            ..gnome()
        }));
        assert!(disable_on_close(false, false));
        assert!(!disable_on_close(true, false));
    }

    #[test]
    fn gates_continue_on_macos_permissions() {
        let mac = State {
            mode: Mode::Direct,
            linux_backend: None,
            gnome_extension: None,
            mac_permissions: Some(MacPermissions {
                screen_recording: true,
                accessibility: false,
            }),
            ..gnome()
        };
        assert!(!mac_permissions_ready(&mac, true));
        assert!(mac_permissions_ready(&mac, false));
        assert!(!mac_permissions_ready(
            &State {
                mac_permissions: Some(MacPermissions {
                    screen_recording: false,
                    accessibility: true
                }),
                ..mac.clone()
            },
            false
        ));
        assert!(mac_permissions_ready(
            &State {
                mac_permissions: None,
                ..mac
            },
            true
        ));
    }
}
