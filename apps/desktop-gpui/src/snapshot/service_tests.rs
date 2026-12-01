//! `DesktopSnapShot.test.ts`: the service against a fake operating system and window.

use super::accessibility::{Context, Rect, Request};
use super::helper::AccessibilityRead;
use super::runtime::{Latch, block_on};
use super::service::*;
use super::shortcut::{Modifier, SnapShotShortcut};
use super::state::*;
use super::store::Store;
use crate::model::keybindings::{Shortcut, parse_shortcut};
use futures_lite::future::Boxed as BoxFuture;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Fake {
    os: Option<Os>,
    active: Mutex<Option<ActiveWindow>>,
    png: Mutex<Vec<u8>>,
    captures: AtomicUsize,
    context: Mutex<Option<Context>>,
    requests: Mutex<Vec<Request>>,
    registered: Mutex<Vec<String>>,
    released: Arc<AtomicUsize>,
    triggers: Mutex<Vec<Trigger>>,
    chord_fails: Mutex<bool>,
    pair_fails: Mutex<bool>,
    permissions: Mutex<MacPermissions>,
    icon: Mutex<Option<String>>,
}

struct Released(Arc<AtomicUsize>);

impl Registration for Released {
    fn release(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Platform for Fake {
    fn os(&self) -> Os {
        self.os.unwrap_or(Os::Windows)
    }
    fn mode(&self) -> Mode {
        Mode::Direct
    }
    fn animations_allowed(&self) -> bool {
        true
    }
    fn active_window(&self) -> BoxFuture<Result<Option<ActiveWindow>, String>> {
        let active = self.active.lock().unwrap().clone();
        Box::pin(async move { Ok(active) })
    }
    fn capture_window(&self, _: ActiveWindow, _: (u32, u32), _: PathBuf) -> BoxFuture<Result<(Vec<u8>, bool), String>> {
        self.captures.fetch_add(1, Ordering::SeqCst);
        let png = self.png.lock().unwrap().clone();
        Box::pin(async move { Ok((png, false)) })
    }
    fn app_icon(&self, _: Option<ActiveWindow>) -> BoxFuture<Option<String>> {
        let icon = self.icon.lock().unwrap().clone();
        Box::pin(async move { icon })
    }
    fn read_accessibility(&self, request: Request) -> AccessibilityRead {
        self.requests.lock().unwrap().push(request);
        let read = AccessibilityRead {
            started: Latch::default(),
            result: Latch::default(),
        };
        read.started.set(());
        read.result.set(self.context.lock().unwrap().clone());
        read
    }
    fn warm(&self, _: bool, _: bool) {}
    fn register_chord(&self, chord: &Shortcut, trigger: Trigger) -> Option<Box<dyn Registration>> {
        if *self.chord_fails.lock().unwrap() {
            return None;
        }
        self.registered.lock().unwrap().push(super::shortcut::accelerator(chord));
        self.triggers.lock().unwrap().push(trigger);
        Some(Box::new(Released(self.released.clone())))
    }
    fn probe_chord(&self, _: &Shortcut) -> Availability {
        Availability::yes(None)
    }
    fn start_pair(&self, modifier: Modifier, trigger: Trigger, _: Trigger) -> BoxFuture<Result<Box<dyn Registration>, String>> {
        let fails = *self.pair_fails.lock().unwrap();
        if !fails {
            self.registered.lock().unwrap().push(format!("pair:{}", modifier.as_str()));
            self.triggers.lock().unwrap().push(trigger);
        }
        let released = self.released.clone();
        Box::pin(async move {
            if fails {
                Err("no hook".into())
            } else {
                Ok(Box::new(Released(released)) as Box<dyn Registration>)
            }
        })
    }
    fn mac_permissions(&self) -> MacPermissions {
        *self.permissions.lock().unwrap()
    }
    fn request_mac_permissions(&self, _: bool) -> BoxFuture<Option<String>> {
        Box::pin(async { None })
    }
    fn mac_setup(&self, _: SetupAction) -> BoxFuture<Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn close(&self) {}
}

#[derive(Default)]
struct Window {
    events: Mutex<Vec<Event>>,
    activations: AtomicUsize,
    transitions: Mutex<bool>,
    flashes: AtomicUsize,
}

impl Hooks for Window {
    fn emit(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
    fn window(&self) -> BoxFuture<Option<WindowInfo>> {
        Box::pin(async {
            Some(WindowInfo {
                title: "T3 Code".into(),
                bounds: Rect::new(0., 0., 1100., 780.),
            })
        })
    }
    fn reveal(&self) -> BoxFuture<()> {
        Box::pin(async {})
    }
    fn activate(&self) {
        self.activations.fetch_add(1, Ordering::SeqCst);
    }
    fn begin_transition(&self, _: String, _: Rect, _: Arc<Vec<u8>>, _: bool, _: Option<Rect>) -> BoxFuture<bool> {
        let started = *self.transitions.lock().unwrap();
        Box::pin(async move { started })
    }
    fn flash(&self, _: Rect, _: bool) -> BoxFuture<()> {
        self.flashes.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
    fn dispose_feedback(&self) {}
    fn transition_animating(&self) -> bool {
        false
    }
    fn animate_transition(&self, _: String, _: Destination) -> BoxFuture<()> {
        Box::pin(async {})
    }
    fn dismiss_transition(&self, _: &str) {}
    fn complete_transition(&self, _: String) -> BoxFuture<()> {
        Box::pin(async {})
    }
}

struct Harness {
    platform: Arc<Fake>,
    window: Arc<Window>,
    service: Arc<SnapShots>,
    dir: PathBuf,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn harness(os: Os) -> Harness {
    let platform = Arc::new(Fake {
        os: Some(os),
        ..Fake::default()
    });
    *platform.png.lock().unwrap() = super::test_png();
    *platform.active.lock().unwrap() = Some(ActiveWindow {
        id: 7,
        title: "Notes".into(),
        bounds: Rect::new(100., 200., 800., 600.),
        owner_name: "Editor.exe".into(),
        process_id: 42,
        path: "C:\\Editor.exe".into(),
        bundle_id: None,
    });
    *platform.permissions.lock().unwrap() = MacPermissions {
        screen_recording: true,
        accessibility: true,
    };
    let window = Arc::new(Window::default());
    let dir = std::env::temp_dir().join(format!("t3-snapshot-service-{}", uuid::Uuid::new_v4()));
    let service = SnapShots::new(platform.clone(), window.clone(), Store::new(dir.clone()));
    Harness {
        platform,
        window,
        service,
        dir,
    }
}

fn enabled() -> Settings {
    Settings {
        enabled: true,
        ..Settings::default()
    }
}

fn chord(text: &str) -> SnapShotShortcut {
    SnapShotShortcut::Chord(parse_shortcut(text).unwrap())
}

#[test]
fn capture_fails_closed_while_disabled() {
    let h = harness(Os::Windows);
    block_on(h.service.configure(Settings::default()));
    assert_eq!(block_on(h.service.capture()), Err(Operation::Disabled));
    assert_eq!(h.platform.captures.load(Ordering::SeqCst), 0);
}

#[test]
fn persists_a_capture_with_its_context_and_announces_it() {
    let h = harness(Os::Windows);
    *h.platform.context.lock().unwrap() = Some(Context {
        accessible_text: Some("Hello".into()),
        accessibility: None,
    });
    *h.platform.icon.lock().unwrap() = Some("data:image/png;base64,AA==".into());
    block_on(h.service.configure(enabled()));
    block_on(h.service.capture()).unwrap();
    let pending = block_on(h.service.list_pending()).unwrap();
    assert_eq!(pending.len(), 1);
    let capture = &pending[0];
    // Windows owner names drop `.exe`.
    assert_eq!(capture.source.app_name, "Editor");
    assert_eq!(capture.source.window_title, "Notes");
    assert_eq!(capture.source.accessible_text.as_deref(), Some("Hello"));
    assert_eq!(capture.source.app_icon_data_url.as_deref(), Some("data:image/png;base64,AA=="));
    assert!(capture.name.starts_with("window-") && !capture.name.contains(':'));
    let request = &h.platform.requests.lock().unwrap()[0];
    assert_eq!((request.image_size.width, request.image_size.height), (4, 3));
    assert_eq!(request.active.process_id, 42);
    let events = h.window.events.lock().unwrap().clone();
    assert!(matches!(&events[..], [Event::Requested(a), Event::Ready(b)] if a == b && *a == capture.id));
    assert_eq!(h.window.activations.load(Ordering::SeqCst), 1);
    assert_eq!(h.window.flashes.load(Ordering::SeqCst), 1);
    let (read, png) = block_on(h.service.read(&capture.id)).unwrap();
    assert_eq!((read.id.as_str(), png), (capture.id.as_str(), super::test_png()));
    block_on(h.service.acknowledge(&capture.id)).unwrap();
    assert!(block_on(h.service.list_pending()).unwrap().is_empty());
}

#[test]
fn an_animated_capture_starts_instead_of_activating() {
    let h = harness(Os::Mac);
    *h.window.transitions.lock().unwrap() = true;
    block_on(h.service.configure(enabled()));
    block_on(h.service.capture()).unwrap();
    let events = h.window.events.lock().unwrap().clone();
    assert!(matches!(&events[..], [Event::Requested(_), Event::Started(_), Event::Ready(_)]));
    assert_eq!(h.window.activations.load(Ordering::SeqCst), 0);
    assert_eq!(h.window.flashes.load(Ordering::SeqCst), 0);
}

#[test]
fn bounds_window_titles_on_utf16_units() {
    for (length, suffix, expected) in [(1_000, "", 1_000), (1_001, "", 1_000), (999, "😀", 999)] {
        let h = harness(Os::Windows);
        if let Some(active) = h.platform.active.lock().unwrap().as_mut() {
            active.title = format!("{}{suffix}", "a".repeat(length));
        }
        block_on(h.service.configure(enabled()));
        block_on(h.service.capture()).unwrap();
        let title = block_on(h.service.list_pending()).unwrap()[0].source.window_title.clone();
        assert_eq!(super::accessibility::utf16_len(&title), expected);
    }
}

#[test]
fn an_unavailable_window_fails_with_its_message_and_leaves_nothing_behind() {
    let h = harness(Os::Windows);
    *h.platform.active.lock().unwrap() = None;
    block_on(h.service.configure(enabled()));
    assert_eq!(block_on(h.service.capture()), Err(Operation::WindowUnavailable));
    let state = block_on(h.service.state());
    assert_eq!(state.message.as_deref(), Some("The active window is not available for capture."));
    assert!(matches!(h.window.events.lock().unwrap().last(), Some(Event::Failed(Some(_)))));
    assert!(block_on(h.service.list_pending()).unwrap().is_empty());
}

#[test]
fn an_unrelated_setting_change_keeps_the_registered_shortcut() {
    let h = harness(Os::Windows);
    let settings = Settings {
        shortcut: chord("mod+shift+2"),
        ..enabled()
    };
    block_on(h.service.configure(settings.clone()));
    assert_eq!(*h.platform.registered.lock().unwrap(), vec!["CommandOrControl+Shift+2"]);
    block_on(h.service.configure(Settings {
        flash: false,
        play_sound: false,
        ..settings.clone()
    }));
    assert_eq!(h.platform.registered.lock().unwrap().len(), 1);
    assert_eq!(h.platform.released.load(Ordering::SeqCst), 0);
    block_on(h.service.configure(Settings {
        shortcut: chord("mod+shift+3"),
        ..settings
    }));
    assert_eq!(h.platform.released.load(Ordering::SeqCst), 1);
    assert_eq!(h.platform.registered.lock().unwrap().last().map(String::as_str), Some("CommandOrControl+Shift+3"));
    let state = block_on(h.service.state());
    assert!(state.shortcut_registered);
    assert_eq!(state.shortcut_message, None);
}

#[test]
fn reports_observed_modifier_pairs_and_registration_failures() {
    let h = harness(Os::Windows);
    block_on(h.service.configure(Settings {
        shortcut: SnapShotShortcut::ModifierPair(Modifier::Alt),
        ..enabled()
    }));
    let state = block_on(h.service.state());
    assert!(state.shortcut_registered);
    assert_eq!(
        state.shortcut_message.as_deref(),
        Some("Alt + Alt is observed and cannot be reserved exclusively. This key can also activate app menu bars.")
    );
    *h.platform.chord_fails.lock().unwrap() = true;
    block_on(h.service.configure(Settings {
        shortcut: chord("ctrl+alt+k"),
        ..enabled()
    }));
    let state = block_on(h.service.state());
    assert!(!state.shortcut_registered);
    assert_eq!(
        state.shortcut_message.as_deref(),
        Some("This shortcut is already used by the system or another app.")
    );
    assert!(state.windows);
}

#[test]
fn checks_shortcuts_before_saving() {
    let h = harness(Os::Mac);
    block_on(h.service.configure(enabled()));
    assert_eq!(
        block_on(h.service.check_shortcut(&chord("mod+c"))),
        Availability::no("This shortcut is Copy in most apps.")
    );
    assert_eq!(block_on(h.service.check_shortcut(&chord("mod+shift+2"))), Availability::yes(None));
    assert_eq!(
        block_on(h.service.check_shortcut(&SnapShotShortcut::ModifierPair(Modifier::Meta))),
        Availability::yes(Some("Command + Command is observed and cannot be reserved exclusively.".into()))
    );
    *h.platform.pair_fails.lock().unwrap() = true;
    assert_eq!(
        block_on(h.service.check_shortcut(&SnapShotShortcut::BothShiftKeys)),
        Availability::no("Shift + Shift is not available on this system.")
    );
}

#[test]
fn shortcut_bursts_capture_once_and_suppression_holds_them() {
    let h = harness(Os::Windows);
    block_on(h.service.configure(enabled()));
    let trigger = h.platform.triggers.lock().unwrap()[0].clone();
    trigger();
    trigger();
    for _ in 0..200 {
        if h.platform.captures.load(Ordering::SeqCst) > 0 && !block_on(h.service.list_pending()).unwrap().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(h.platform.captures.load(Ordering::SeqCst), 1);
    assert!(block_on(h.service.state()).shortcut_verified == Some(true));
    h.service.set_shortcut_suppressed(true);
    std::thread::sleep(std::time::Duration::from_millis(250));
    trigger();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(h.platform.captures.load(Ordering::SeqCst), 1);
}

#[test]
fn a_replaced_shortcut_no_longer_captures() {
    let h = harness(Os::Windows);
    block_on(h.service.configure(enabled()));
    let old = h.platform.triggers.lock().unwrap()[0].clone();
    block_on(h.service.configure(Settings {
        shortcut: chord("ctrl+alt+k"),
        ..enabled()
    }));
    old();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(h.platform.captures.load(Ordering::SeqCst), 0);
}

#[test]
fn flags_revoked_macos_permissions_and_re_registers_once_they_return() {
    let h = harness(Os::Mac);
    block_on(h.service.configure(enabled()));
    assert!(block_on(h.service.state()).shortcut_registered);
    *h.platform.permissions.lock().unwrap() = MacPermissions {
        screen_recording: false,
        accessibility: true,
    };
    let state = block_on(h.service.state());
    assert_eq!(state.message.as_deref(), Some(MAC_SCREEN_MESSAGE));
    assert_eq!(
        state.mac_permissions,
        Some(MacPermissions {
            screen_recording: false,
            accessibility: true
        })
    );
    block_on(h.service.configure(Settings {
        include_accessibility: false,
        ..enabled()
    }));
    assert!(!block_on(h.service.state()).shortcut_registered);
    *h.platform.permissions.lock().unwrap() = MacPermissions {
        screen_recording: true,
        accessibility: false,
    };
    let state = block_on(h.service.state());
    assert_eq!(state.message, None);
    assert!(state.shortcut_registered);
}

#[test]
fn names_missing_macos_permissions() {
    let none = MacPermissions::default();
    assert_eq!(mac_permission_message(none, true), Some(MAC_BOTH_MESSAGE));
    assert_eq!(mac_permission_message(none, false), Some(MAC_SCREEN_MESSAGE));
    assert_eq!(
        mac_permission_message(MacPermissions { screen_recording: true, accessibility: false }, true),
        Some(MAC_ACCESSIBILITY_MESSAGE)
    );
}

#[test]
fn explains_setup_failures() {
    assert_eq!(
        setup_error(SetupAction::InstallKdeHelper, SetupReason::Unsupported),
        "Helper setup requires a KDE Plasma Wayland session outside a sandbox."
    );
    assert_eq!(setup_error(SetupAction::EnableExtension, SetupReason::Failed), "Could not set up the GNOME extension.");
    assert_eq!(
        config_error(false, Some("Alt+Super+C is already used by Hyprland. Choose another shortcut.")),
        "Couldn't prepare your capture shortcut changes. Alt+Super+C is already used by Hyprland. Choose another shortcut."
    );
    assert_eq!(
        config_error(true, Some("Your config changed since this preview. Review changes again before saving.")),
        "Couldn't save your capture shortcut. Your config changed since this preview. Review changes again before saving."
    );
}

#[test]
fn reads_settings_from_the_client_settings() {
    let client = serde_json::json!({
        "snapShotEnabled": true,
        "snapShotIncludeAccessibility": false,
        "snapShotShortcut": {"kind": "modifier-pair", "modifier": "meta"},
        "snapShotPlaySound": false,
        "snapShotSound": "camera-shutter",
        "snapShotFlash": false,
    });
    let settings = Settings::from_client(client.as_object().unwrap());
    assert_eq!(
        settings,
        Settings {
            enabled: true,
            include_accessibility: false,
            shortcut: SnapShotShortcut::ModifierPair(Modifier::Meta),
            play_sound: false,
            sound: Sound::CameraShutter,
            flash: false,
            animations: true,
        }
    );
    assert_eq!(Settings::from_client(&serde_json::Map::new()), Settings::default());
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::snapshot::linux::capture::Connect;
    use crate::snapshot::linux::dbus::{self, Arg, BusError, SharedBus};
    use crate::snapshot::linux::fake::{FakeBus, unknown};
    use crate::snapshot::linux::session::tests::env;
    use crate::snapshot::linux::session::Env;
    use crate::snapshot::linux_platform::Linux;

    struct LinuxFake {
        linux: Linux,
    }

    impl Platform for LinuxFake {
        fn os(&self) -> Os {
            Os::Linux
        }
        fn mode(&self) -> Mode {
            Mode::Portal
        }
        fn animations_allowed(&self) -> bool {
            true
        }
        fn active_window(&self) -> BoxFuture<Result<Option<ActiveWindow>, String>> {
            Box::pin(async { Ok(None) })
        }
        fn capture_window(&self, _: ActiveWindow, _: (u32, u32), _: PathBuf) -> BoxFuture<Result<(Vec<u8>, bool), String>> {
            Box::pin(async { Err(String::new()) })
        }
        fn app_icon(&self, _: Option<ActiveWindow>) -> BoxFuture<Option<String>> {
            Box::pin(async { None })
        }
        fn read_accessibility(&self, _: Request) -> AccessibilityRead {
            let read = AccessibilityRead {
                started: Latch::default(),
                result: Latch::default(),
            };
            read.started.set(());
            read.result.set(None);
            read
        }
        fn warm(&self, _: bool, _: bool) {}
        fn register_chord(&self, _: &Shortcut, _: Trigger) -> Option<Box<dyn Registration>> {
            None
        }
        fn probe_chord(&self, _: &Shortcut) -> Availability {
            Availability::no("")
        }
        fn start_pair(&self, _: Modifier, _: Trigger, _: Trigger) -> BoxFuture<Result<Box<dyn Registration>, String>> {
            Box::pin(async { Err(String::new()) })
        }
        fn mac_permissions(&self) -> MacPermissions {
            MacPermissions::default()
        }
        fn request_mac_permissions(&self, _: bool) -> BoxFuture<Option<String>> {
            Box::pin(async { None })
        }
        fn mac_setup(&self, _: SetupAction) -> BoxFuture<Result<(), String>> {
            Box::pin(async { Err(String::new()) })
        }
        fn close(&self) {}
        fn linux(&self) -> Option<&Linux> {
            Some(&self.linux)
        }
    }

    fn platform(env: Env, bus: Arc<FakeBus>) -> Arc<LinuxFake> {
        let connect: Connect = Arc::new(move || {
            let bus: SharedBus = bus.clone();
            Box::pin(async move { Ok(bus) })
        });
        let mut linux = Linux::system();
        linux.env = env;
        linux.connect = connect;
        linux.app_id = "com.t3tools.T3Code".into();
        Arc::new(LinuxFake { linux })
    }

    fn service(platform: Arc<LinuxFake>) -> (Arc<SnapShots>, Arc<Window>) {
        let window = Arc::new(Window::default());
        let dir = std::env::temp_dir().join(format!("t3-snapshot-linux-{}", uuid::Uuid::new_v4()));
        (SnapShots::new(platform, window.clone(), Store::new(dir)), window)
    }

    /// A portal without window screenshots, GlobalShortcuts, or a GNOME extension.
    fn bare_portal() -> Arc<FakeBus> {
        FakeBus::new(|_, call| match call.member.as_str() {
            "GetAll" if call.destination == "org.freedesktop.portal.Desktop" => {
                Ok(vec![dbus::dict(vec![("version", Arg::U32(2))])])
            }
            "GetAll" => Err(unknown("ServiceUnknown")),
            "Register" => Ok(vec![]),
            _ => Err(BusError::new("Unavailable")),
        })
    }

    #[test]
    fn wayland_refuses_modifier_pairs_except_through_hyprland() {
        let (service, _) = service(platform(env(&[("XDG_CURRENT_DESKTOP", "test-desktop")]), bare_portal()));
        block_on(service.configure(enabled()));
        let state = block_on(service.state());
        assert!(!state.shortcut_registered);
        assert!(state.shortcut_message.unwrap().starts_with("Modifier-pair shortcuts aren't available"));
        assert_eq!(state.linux_backend, Some(Backend::Picker));
        assert!(block_on(service.check_shortcut(&SnapShotShortcut::BothShiftKeys))
            .message
            .unwrap()
            .starts_with("Modifier-pair shortcuts"));
        assert_eq!(
            block_on(service.check_shortcut(&chord("ctrl+shift+2"))),
            Availability::yes(Some("Your desktop will confirm this shortcut when you save it.".into()))
        );
    }

    #[test]
    fn niri_and_hyprland_manage_the_shortcut_in_their_config() {
        let (niri, _) = service(platform(
            env(&[("XDG_CURRENT_DESKTOP", "niri"), ("NIRI_SOCKET", "/run/user/1/niri.sock")]),
            bare_portal(),
        ));
        assert_eq!(
            block_on(niri.check_shortcut(&chord("ctrl+shift+2"))),
            Availability::no("Configure the capture shortcut in your Niri config, not in T3 Code.")
        );
        let (hyprland, _) = service(platform(env(&[("XDG_CURRENT_DESKTOP", "Hyprland")]), bare_portal()));
        assert_eq!(
            block_on(hyprland.check_shortcut(&chord("ctrl+shift+2"))),
            Availability::no("Change the capture binding in your Hyprland config, then save it.")
        );
    }

    #[test]
    fn points_unfinished_setup_at_snapshot_settings() {
        let (service, window) = service(platform(env(&[("XDG_CURRENT_DESKTOP", "Hyprland")]), bare_portal()));
        block_on(service.configure(enabled()));
        assert_eq!(block_on(service.capture()), Err(Operation::SetupRequired));
        assert_eq!(
            block_on(service.state()).message.as_deref(),
            Some("Finish SnapShot setup in Settings → SnapShots.")
        );
        assert!(matches!(window.events.lock().unwrap().last(), Some(Event::Failed(Some(_)))));
    }

    #[test]
    fn a_niri_session_registers_its_capture_endpoint() {
        let bus = bare_portal();
        let (service, _) = service(platform(
            env(&[("XDG_CURRENT_DESKTOP", "niri"), ("NIRI_SOCKET", "/run/user/1/niri.sock")]),
            bus.clone(),
        ));
        block_on(service.configure(enabled()));
        let state = service.clone();
        let state = block_on(async move { state.state().await });
        assert_eq!(state.shortcut_action_registered, Some(true));
        assert!(state.shortcut_binding.unwrap().contains("com.t3tools.T3Code.SnapShot"));
        assert_eq!(
            state.shortcut_message.as_deref(),
            Some("Set up the shortcut to add it to your Niri config.")
        );
        assert_eq!(*bus.names.lock().unwrap(), vec!["com.t3tools.T3Code.SnapShot"]);
        block_on(service.configure(Settings::default()));
        assert_eq!(bus.disconnected(), 1);
    }
}
