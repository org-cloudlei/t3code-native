//! The capture service (`DesktopSnapShot.ts`): the shortcut's registration for the current
//! settings and desktop, one capture at a time, and the pending captures the composer collects.

use super::accessibility::{self, Context, Identity, ImageSize, Rect, Request};
use super::helper::AccessibilityRead;
use super::runtime::{self, Latch};
use super::shortcut::{self, Modifier, SnapShotShortcut};
use super::state::*;
use super::store::{Pending, Source, Store};
use crate::model::keybindings::Shortcut;
use futures_lite::future::Boxed as BoxFuture;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_CAPTURE: (u32, u32) = (2_560, 1_600);
const SHORTCUT_COOLDOWN: Duration = Duration::from_millis(200);
const WAYLAND_PAIR_UNAVAILABLE: &str = "Modifier-pair shortcuts aren't available in this Wayland session. Choose another shortcut or use Take snapshot from the command palette.";
pub const MAC_SCREEN_MESSAGE: &str = "Allow Screen Recording in System Settings, then restart T3 Code.";
pub const MAC_ACCESSIBILITY_MESSAGE: &str = "Allow Accessibility in System Settings, then restart T3 Code.";
pub const MAC_BOTH_MESSAGE: &str =
    "Allow Accessibility and Screen Recording in System Settings, then restart T3 Code.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    SoftPop,
    CameraShutter,
}

/// The `snapShot*` client settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub include_accessibility: bool,
    pub shortcut: SnapShotShortcut,
    pub play_sound: bool,
    pub sound: Sound,
    pub flash: bool,
    pub animations: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: false,
            include_accessibility: true,
            shortcut: SnapShotShortcut::BothShiftKeys,
            play_sound: true,
            sound: Sound::SoftPop,
            flash: true,
            animations: true,
        }
    }
}

impl Settings {
    pub fn from_client(client: &serde_json::Map<String, Value>) -> Self {
        let defaults = Settings::default();
        let flag = |key: &str, default: bool| client.get(key).and_then(Value::as_bool).unwrap_or(default);
        Settings {
            enabled: flag("snapShotEnabled", defaults.enabled),
            include_accessibility: flag("snapShotIncludeAccessibility", defaults.include_accessibility),
            shortcut: client
                .get("snapShotShortcut")
                .and_then(SnapShotShortcut::from_json)
                .unwrap_or(defaults.shortcut),
            play_sound: flag("snapShotPlaySound", defaults.play_sound),
            sound: match client.get("snapShotSound").and_then(Value::as_str) {
                Some("camera-shutter") => Sound::CameraShutter,
                _ => Sound::SoftPop,
            },
            flash: flag("snapShotFlash", defaults.flash),
            animations: flag("snapShotAnimations", defaults.animations),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

/// The foreground window of a direct capture (`ActiveWindow.ts`): a CGWindowNumber or HWND.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveWindow {
    pub id: u64,
    pub title: String,
    pub bounds: Rect,
    pub owner_name: String,
    pub process_id: u32,
    pub path: String,
    pub bundle_id: Option<String>,
}

pub type Trigger = Arc<dyn Fn() + Send + Sync>;

/// A registered shortcut; dropping or releasing it stops delivery.
pub trait Registration: Send + Sync {
    fn release(&self);
}

/// The operating system's side of capture.
pub trait Platform: Send + Sync + 'static {
    fn os(&self) -> Os;
    fn mode(&self) -> Mode;
    /// The system's reduced-motion and rich-animation settings allow motion.
    fn animations_allowed(&self) -> bool;
    fn active_window(&self) -> BoxFuture<Result<Option<ActiveWindow>, String>>;
    /// The window's PNG within `max`; `true` when it is already written to `temp`.
    fn capture_window(&self, active: ActiveWindow, max: (u32, u32), temp: PathBuf) -> BoxFuture<Result<(Vec<u8>, bool), String>>;
    /// The app's icon as a PNG data URL.
    fn app_icon(&self, active: Option<ActiveWindow>) -> BoxFuture<Option<String>>;
    fn read_accessibility(&self, request: Request) -> AccessibilityRead;
    fn warm(&self, accessibility: bool, region: bool);
    fn register_chord(&self, chord: &Shortcut, trigger: Trigger) -> Option<Box<dyn Registration>>;
    fn probe_chord(&self, chord: &Shortcut) -> Availability;
    fn start_pair(&self, modifier: Modifier, trigger: Trigger, failure: Trigger) -> BoxFuture<Result<Box<dyn Registration>, String>>;
    fn mac_permissions(&self) -> MacPermissions;
    /// Asks for what is missing; the message to show when something still is.
    fn request_mac_permissions(&self, include_accessibility: bool) -> BoxFuture<Option<String>>;
    /// `test-mac-capture`, `allow-screen-recording` and `allow-accessibility`.
    fn mac_setup(&self, action: SetupAction) -> BoxFuture<Result<(), String>>;
    fn close(&self);
    /// The captured window in the overlay's coordinates (Windows reports physical pixels).
    fn overlay_bounds(&self, active: &ActiveWindow) -> Rect {
        active.bounds
    }
    #[cfg(target_os = "linux")]
    fn linux(&self) -> Option<&super::linux_platform::Linux> {
        None
    }
}

/// Where a capture lands, as the composer measured its tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Destination {
    /// In screen points.
    pub frame: Rect,
    /// As fractions of the destination window, for compositor flights.
    pub relative_frame: Option<Rect>,
    pub background: gpui_kit::Hsla,
    pub border: gpui_kit::Hsla,
    pub border_width: f32,
    pub corner_radius: f32,
    pub scale_factor: f32,
    pub details: Option<(String, String, Option<String>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub title: String,
    pub bounds: Rect,
}

/// What capture needs from the app's own window and overlays.
pub trait Hooks: Send + Sync + 'static {
    fn emit(&self, event: Event);
    fn window(&self) -> BoxFuture<Option<WindowInfo>>;
    /// Restores and shows the window (before a compositor activates it).
    fn reveal(&self) -> BoxFuture<()>;
    fn activate(&self);
    /// macOS and Windows: the overlay card's start; `false` when it could not show.
    fn begin_transition(&self, id: String, source: Rect, png: Arc<Vec<u8>>, flash: bool, destination: Option<Rect>) -> BoxFuture<bool>;
    fn flash(&self, bounds: Rect, animated: bool) -> BoxFuture<()>;
    fn dispose_feedback(&self);
    fn transition_animating(&self) -> bool;
    fn animate_transition(&self, id: String, destination: Destination) -> BoxFuture<()>;
    fn dismiss_transition(&self, id: &str);
    fn complete_transition(&self, id: String) -> BoxFuture<()>;
}

/// `DesktopSnapShotError`'s operations, with the messages the renderer shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    ListPending,
    Read,
    Acknowledge,
    Unsupported,
    Disabled,
    NoWindowSelected,
    WindowUnavailable,
    SetupRequired,
    Capture,
}

impl Operation {
    pub fn message(self) -> &'static str {
        match self {
            Operation::ListPending => "Could not list pending snapshots.",
            Operation::Read => "Could not read the snapshot.",
            Operation::Acknowledge => "Could not remove the snapshot.",
            Operation::Unsupported => "SnapShots are not supported here.",
            Operation::Disabled => "Enable SnapShots in Settings first.",
            Operation::NoWindowSelected => "No window was selected.",
            Operation::WindowUnavailable => "The active window is not available for capture.",
            Operation::SetupRequired => "Finish SnapShot setup in Settings → SnapShots.",
            Operation::Capture => "Could not capture the active window.",
        }
    }
}

/// `DesktopSnapShotSetupError.message` for the setup a user ran.
pub fn setup_error(action: SetupAction, reason: SetupReason) -> String {
    use SetupAction::*;
    let kde = matches!(action, InstallKdeHelper | RemoveKdeHelper);
    let hyprland = matches!(action, InstallHyprlandHelper | RemoveHyprlandHelper);
    match reason {
        SetupReason::Unsupported if action == TestMacCapture => "Test capture requires macOS.".into(),
        SetupReason::Unsupported if hyprland => {
            "Helper setup requires a Hyprland Wayland session outside a sandbox.".into()
        }
        SetupReason::Unsupported if kde => {
            "Helper setup requires a KDE Plasma Wayland session outside a sandbox.".into()
        }
        SetupReason::Unsupported => "Extension setup requires a GNOME Wayland session outside a sandbox.".into(),
        SetupReason::ShortcutPermissions => "Could not open shortcut permissions.".into(),
        SetupReason::Failed if hyprland => "Could not set up Hyprland capture.".into(),
        SetupReason::Failed if kde => "Could not set up KDE capture.".into(),
        SetupReason::Failed => "Could not set up the GNOME extension.".into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupReason {
    Unsupported,
    Failed,
    ShortcutPermissions,
}

/// `DesktopSnapShotSetupError.message` for config previews and saves.
pub fn config_error(apply: bool, cause: Option<&str>) -> String {
    let summary = if apply {
        "Couldn't save your capture shortcut."
    } else {
        "Couldn't prepare your capture shortcut changes."
    };
    match cause.filter(|c| !c.is_empty()) {
        Some(cause) => format!("{summary} {cause}"),
        None => summary.into(),
    }
}

pub fn mac_permission_message(permissions: MacPermissions, include_accessibility: bool) -> Option<&'static str> {
    let accessibility = !include_accessibility || permissions.accessibility;
    match (accessibility, permissions.screen_recording) {
        (false, false) => Some(MAC_BOTH_MESSAGE),
        (false, true) => Some(MAC_ACCESSIBILITY_MESSAGE),
        (true, false) => Some(MAC_SCREEN_MESSAGE),
        (true, true) => None,
    }
}

fn observed_pair_message(modifier: Modifier, os: Os) -> String {
    let label = shortcut::pair_label(modifier, os == Os::Mac);
    let base = format!("{label} is observed and cannot be reserved exclusively.");
    match (modifier, os) {
        (Modifier::Meta, Os::Windows | Os::Linux) => format!("{base} This key can also open the system's own menu."),
        (Modifier::Alt, Os::Windows) => format!("{base} This key can also activate app menu bars."),
        _ => base,
    }
}

/// A capture prepared but not yet persisted.
struct Prepared {
    id: String,
    captured_at: String,
    source_name: String,
    active: Option<ActiveWindow>,
    linux_window: Option<LinuxWindow>,
    context: Option<Latch<Option<Context>>>,
    png: Vec<u8>,
    temp_ready: bool,
}

/// What a Linux backend knew about the captured window.
#[derive(Clone, Debug, PartialEq)]
pub struct LinuxWindow {
    pub title: String,
    pub app_name: String,
    pub app_identifier: String,
    pub process_id: u32,
    pub bounds: Rect,
    pub client_bounds: Option<Rect>,
    pub accessibility_bounds_reliable: bool,
}

#[derive(Default)]
struct Inner {
    settings: Settings,
    state: State,
    initialized: bool,
    shortcut_verified: bool,
    suppressed: bool,
    last_shortcut: Option<Instant>,
    generation: u64,
    registration: Option<Box<dyn Registration>>,
    registered_accelerator: Option<String>,
    #[cfg(target_os = "linux")]
    portal: Option<Arc<super::linux::portal_shortcut::PortalShortcut>>,
    #[cfg(target_os = "linux")]
    feedback: Option<(String, Arc<dyn super::linux::capture::Feedback>)>,
}

pub struct SnapShots {
    pub platform: Arc<dyn Platform>,
    hooks: Arc<dyn Hooks>,
    pub store: Store,
    inner: Mutex<Inner>,
    capturing: AtomicBool,
    configuring: async_lock::Mutex<()>,
}

fn capture_mode_message(os: Os) -> &'static str {
    if os == Os::Linux {
        "SnapShots require a Wayland session. X11 capture is not supported."
    } else {
        "SnapShots are not supported on this platform."
    }
}

impl SnapShots {
    pub fn new(platform: Arc<dyn Platform>, hooks: Arc<dyn Hooks>, store: Store) -> Arc<SnapShots> {
        let mode = platform.mode();
        Arc::new(SnapShots {
            platform,
            hooks,
            store,
            inner: Mutex::new(Inner {
                state: State {
                    mode,
                    ..State::default()
                },
                ..Inner::default()
            }),
            capturing: AtomicBool::new(false),
            configuring: async_lock::Mutex::new(()),
        })
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn settings(&self) -> Settings {
        self.inner().settings.clone()
    }

    fn release_shortcut(&self, inner: &mut Inner) {
        inner.generation += 1;
        #[cfg(target_os = "linux")]
        if let Some(portal) = inner.portal.take() {
            portal.close();
        }
        if let Some(registration) = inner.registration.take() {
            registration.release();
        }
        inner.registered_accelerator = None;
    }

    #[cfg(target_os = "linux")]
    fn close_linux_feedback(&self, id: Option<&str>) {
        let mut inner = self.inner();
        if inner
            .feedback
            .as_ref()
            .is_some_and(|(current, _)| id.is_none_or(|id| id == current))
            && let Some((_, feedback)) = inner.feedback.take()
        {
            feedback.close();
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn close_linux_feedback(&self, _: Option<&str>) {}

    fn set_failure(&self, message: String, id: Option<String>) {
        self.inner().state.message = Some(message);
        self.hooks.emit(Event::Failed(id));
    }

    fn set_shortcut_failure(&self, message: String) {
        {
            let mut inner = self.inner();
            inner.shortcut_verified = false;
            inner.state.shortcut_registered = false;
            inner.state.shortcut_message = Some(message);
        }
        self.hooks.emit(Event::Failed(None));
    }

    fn trigger(self: &Arc<Self>, generation: u64) -> Trigger {
        let weak = Arc::downgrade(self);
        Arc::new(move || {
            let Some(service) = weak.upgrade() else { return };
            if service.inner().generation != generation {
                return;
            }
            runtime::detach(async move {
                let _ = service.capture_from_shortcut().await;
            });
        })
    }

    async fn capture_from_shortcut(self: &Arc<Self>) -> Result<(), Operation> {
        {
            let mut inner = self.inner();
            // Repeated shortcuts must not replace a capture during its flight.
            if inner.suppressed || self.hooks.transition_animating() {
                return Ok(());
            }
            inner.shortcut_verified = true;
            let now = Instant::now();
            if inner.last_shortcut.is_some_and(|at| now.duration_since(at) < SHORTCUT_COOLDOWN) {
                return Ok(());
            }
            inner.last_shortcut = Some(now);
        }
        self.capture().await
    }

    pub fn set_shortcut_suppressed(&self, suppressed: bool) {
        self.inner().suppressed = suppressed;
    }

    pub async fn initialize(self: &Arc<Self>, settings: Settings) {
        let _guard = self.configuring.lock().await;
        self.apply_settings(settings, None, false).await;
    }

    pub async fn configure(self: &Arc<Self>, settings: Settings) {
        let _guard = self.configuring.lock().await;
        self.apply_settings(settings, None, false).await;
    }

    async fn apply_settings(self: &Arc<Self>, settings: Settings, requested_permission: Option<String>, force: bool) {
        let os = self.platform.os();
        let mode = self.platform.mode();
        let previous = std::mem::replace(&mut self.inner().settings, settings.clone());
        let shortcut = settings.shortcut.clone();
        self.platform.warm(
            settings.enabled && settings.include_accessibility && mode != Mode::Unavailable,
            settings.enabled && os == Os::Windows,
        );
        if !settings.enabled || mode == Mode::Unavailable || (!settings.flash && !settings.animations) {
            self.hooks.dispose_feedback();
        }
        if !settings.enabled || !settings.animations || mode == Mode::Unavailable {
            self.close_linux_feedback(None);
        }
        // Unrelated settings saves must not uninstall the hook or drop an approved session.
        let inputs_changed = settings.enabled != previous.enabled
            || settings.include_accessibility != previous.include_accessibility
            || !shortcut::same(&shortcut, &previous.shortcut);
        #[cfg(target_os = "linux")]
        let portal_unchanged = self.inner().portal.is_some()
            && settings.enabled
            && previous.enabled
            && (self.platform.linux().is_some_and(|l| super::linux::session::is_hyprland(&l.env))
                || (shortcut.chord().is_some()
                    && previous.shortcut.chord().is_some()
                    && shortcut::same(&shortcut, &previous.shortcut)));
        #[cfg(not(target_os = "linux"))]
        let portal_unchanged = false;
        {
            let mut inner = self.inner();
            if !force && (portal_unchanged || (inner.initialized && !inputs_changed)) {
                inner.state.shortcut = shortcut;
                return;
            }
            inner.initialized = true;
            self.release_shortcut(&mut inner);
            inner.shortcut_verified = false;
        }
        let generation = self.inner().generation;
        let set = |state: State| self.inner().state = state;
        let base = State {
            mode,
            shortcut: shortcut.clone(),
            ..State::default()
        };
        if !settings.enabled || mode == Mode::Unavailable {
            set(State {
                message: (mode == Mode::Unavailable).then(|| capture_mode_message(os).to_owned()),
                ..base
            });
            return;
        }
        let permission = requested_permission.or_else(|| {
            (os == Os::Mac)
                .then(|| mac_permission_message(self.platform.mac_permissions(), settings.include_accessibility))
                .flatten()
                .map(str::to_owned)
        });
        if let Some(message) = permission {
            set(State {
                message: Some(message),
                ..base
            });
            return;
        }
        #[cfg(target_os = "linux")]
        if mode == Mode::Portal
            && let Some(linux) = self.platform.linux()
        {
            self.apply_linux(linux, &settings, base, generation).await;
            return;
        }
        let trigger = self.trigger(generation);
        let registered = match shortcut.pair() {
            Some(modifier) => {
                let failure: Trigger = {
                    let (weak, shortcut) = (Arc::downgrade(self), shortcut.clone());
                    Arc::new(move || {
                        if let Some(service) = weak.upgrade() {
                            service.set_shortcut_failure(shortcut::registration_failure_message(&shortcut, os == Os::Mac));
                        }
                    })
                };
                match self.platform.start_pair(modifier, trigger, failure).await {
                    Ok(registration) => {
                        self.inner().registration = Some(registration);
                        true
                    }
                    Err(_) => false,
                }
            }
            None => match shortcut.chord().and_then(|chord| {
                self.platform
                    .register_chord(chord, trigger)
                    .map(|registration| (registration, shortcut::accelerator(chord)))
            }) {
                Some((registration, accelerator)) => {
                    let mut inner = self.inner();
                    inner.registration = Some(registration);
                    inner.registered_accelerator = Some(accelerator);
                    true
                }
                None => false,
            },
        };
        set(State {
            shortcut_registered: registered,
            shortcut_message: Some(if registered {
                match shortcut.pair() {
                    Some(modifier) => observed_pair_message(modifier, os),
                    None => String::new(),
                }
            } else {
                shortcut::registration_failure_message(&shortcut, os == Os::Mac)
            })
            .filter(|message| !message.is_empty()),
            ..base
        });
    }

    #[cfg(target_os = "linux")]
    async fn apply_linux(self: &Arc<Self>, linux: &super::linux_platform::Linux, settings: &Settings, base: State, generation: u64) {
        use super::linux::{niri_shortcut, portal_shortcut::PortalShortcut, session};
        let shortcut = settings.shortcut.clone();
        if session::niri_socket(&linux.env).is_some() {
            let trigger = self.trigger(generation);
            let failure: Trigger = {
                let weak = Arc::downgrade(self);
                Arc::new(move || {
                    if let Some(service) = weak.upgrade() {
                        service.set_shortcut_failure("The Niri capture endpoint disconnected. Restart T3 Code.".into());
                    }
                })
            };
            let registered = match (linux.connect)().await {
                Ok(bus) => niri_shortcut::start(&linux.app_id, bus, trigger, failure).await.ok(),
                Err(_) => None,
            };
            let ok = registered.is_some();
            if let Some(endpoint) = registered {
                self.inner().registration = Some(Box::new(NiriRegistration(Mutex::new(Some(endpoint)))));
            }
            self.inner().state = State {
                linux_backend: Some(Backend::Niri),
                shortcut_binding: Some(session::niri_binding(&linux.app_id)),
                shortcut_config_path: Some(super::config::niri_config_path(&linux.home, &linux.env).to_string_lossy().into_owned()),
                shortcut_action_registered: Some(ok),
                shortcut_message: Some(if ok {
                    "Set up the shortcut to add it to your Niri config.".into()
                } else {
                    "Could not start the Niri capture endpoint. Another T3 Code instance may be using it.".into()
                }),
                ..base
            };
            return;
        }
        let hyprland = session::is_hyprland(&linux.env);
        if shortcut.pair().is_some() && !hyprland {
            self.inner().state = State {
                shortcut_message: Some(WAYLAND_PAIR_UNAVAILABLE.into()),
                ..base
            };
            return;
        }
        self.inner().state = base;
        // Hyprland binds a stable action, so a modifier-pair preference keeps it.
        let chord = shortcut.chord().cloned().unwrap_or_else(|| Shortcut {
            key: "2".into(),
            ctrl: true,
            shift: true,
            ..Shortcut::default()
        });
        let trigger = match shortcut::portal_trigger(&chord) {
            Ok(trigger) => trigger,
            Err(message) => {
                self.inner().state.shortcut_message = Some(message);
                return;
            }
        };
        let bus = match (linux.connect)().await {
            Ok(bus) => bus,
            Err(_) => {
                self.inner().state.shortcut_message =
                    Some("Could not connect to your desktop's shortcut service.".into());
                return;
            }
        };
        let capture = self.trigger(generation);
        let changed: Trigger = {
            let weak = Arc::downgrade(self);
            Arc::new(move || {
                let Some(service) = weak.upgrade() else { return };
                if service.inner().generation != generation {
                    return;
                }
                service.inner().shortcut_verified = false;
                service.hooks.emit(Event::ShortcutChanged);
            })
        };
        let portal = PortalShortcut::start(&linux.app_id, trigger, bus, linux.env.clone(), hyprland, capture, changed);
        self.inner().portal = Some(Arc::new(portal));
    }

    /// `checkShortcut`.
    pub async fn check_shortcut(&self, candidate: &SnapShotShortcut) -> Availability {
        let os = self.platform.os();
        let mode = self.platform.mode();
        if mode == Mode::Unavailable {
            return Availability::no("SnapShots are not supported on this platform.");
        }
        #[cfg(target_os = "linux")]
        if mode == Mode::Portal
            && let Some(linux) = self.platform.linux()
        {
            use super::linux::session;
            if session::niri_socket(&linux.env).is_some() {
                return Availability::no("Configure the capture shortcut in your Niri config, not in T3 Code.");
            }
            if session::is_hyprland(&linux.env) {
                return Availability::no("Change the capture binding in your Hyprland config, then save it.");
            }
        }
        if let Some(modifier) = candidate.pair() {
            if mode == Mode::Portal {
                return Availability::no(WAYLAND_PAIR_UNAVAILABLE);
            }
            let available = match self.platform.start_pair(modifier, Arc::new(|| {}), Arc::new(|| {})).await {
                Ok(probe) => {
                    probe.release();
                    true
                }
                Err(_) => false,
            };
            return Availability {
                available,
                message: Some(if available {
                    observed_pair_message(modifier, os)
                } else {
                    shortcut::registration_failure_message(candidate, os == Os::Mac)
                }),
            };
        }
        let Some(chord) = candidate.chord() else {
            return Availability::no("Unsupported shortcut.");
        };
        if let Some(conflict) = shortcut::system_conflict(chord) {
            return Availability::no(conflict);
        }
        if mode == Mode::Portal {
            return match shortcut::portal_trigger(chord) {
                Ok(_) => Availability::yes(Some("Your desktop will confirm this shortcut when you save it.".into())),
                Err(message) => Availability::no(message),
            };
        }
        if self.inner().registered_accelerator.as_deref() == Some(&shortcut::accelerator(chord)) {
            return Availability::yes(None);
        }
        self.platform.probe_chord(chord)
    }

    /// `capture`: one at a time; a capture requested during another is dropped.
    pub async fn capture(self: &Arc<Self>) -> Result<(), Operation> {
        let settings = self.settings();
        if !settings.enabled {
            return Err(Operation::Disabled);
        }
        if self.capturing.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let prepared = self.prepare(&settings).await;
        self.capturing.store(false, Ordering::Release);
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err((operation, id)) => {
                if let Some(id) = &id {
                    self.discard(id);
                }
                self.set_failure(operation.message().into(), id);
                return Err(operation);
            }
        };
        let id = prepared.id.clone();
        match self.persist(prepared).await {
            Ok(()) => {
                self.inner().state.message = None;
                self.hooks.emit(Event::Ready(id));
                Ok(())
            }
            Err(operation) => {
                self.discard(&id);
                self.inner().state.message = Some(operation.message().into());
                self.hooks.emit(Event::Failed(Some(id)));
                Err(operation)
            }
        }
    }

    fn discard(&self, id: &str) {
        self.close_linux_feedback(Some(id));
        self.hooks.dismiss_transition(id);
        self.store.discard(id);
    }

    #[cfg_attr(not(target_os = "linux"), allow(unused_mut, unused_assignments))]
    async fn prepare(self: &Arc<Self>, settings: &Settings) -> Result<Prepared, (Operation, Option<String>)> {
        let id = uuid::Uuid::new_v4().to_string();
        let mode = self.platform.mode();
        if mode == Mode::Unavailable {
            return Err((Operation::Unsupported, Some(id)));
        }
        let fail = |operation: Operation| (operation, Some(id.clone()));
        // Retire feedback first so rapid captures cannot photograph the previous overlay.
        self.close_linux_feedback(None);
        self.hooks.dispose_feedback();
        self.store.prepare().map_err(|_| fail(Operation::Capture))?;
        self.hooks.emit(Event::Requested(id.clone()));
        let os = self.platform.os();
        let destination = self.hooks.window().await;
        let reveal = (os == Os::Windows).then(|| runtime::spawn(self.hooks.reveal()));
        let mut active = None;
        let mut linux_window: Option<LinuxWindow> = None;
        let (png, temp_ready, source_name);
        #[cfg(target_os = "linux")]
        let mut linux_feedback: Option<Arc<dyn super::linux::capture::Feedback>> = None;
        if mode == Mode::Direct {
            let window = self
                .platform
                .active_window()
                .await
                .map_err(|_| fail(Operation::Capture))?
                .ok_or_else(|| fail(Operation::WindowUnavailable))?;
            let max = (
                (window.bounds.width.max(1.) as u32).min(MAX_CAPTURE.0),
                (window.bounds.height.max(1.) as u32).min(MAX_CAPTURE.1),
            );
            let (bytes, ready) = self
                .platform
                .capture_window(window.clone(), max, self.store.temp_png(&id))
                .await
                .map_err(|_| fail(Operation::Capture))?;
            source_name = [window.title.trim(), window.owner_name.trim()]
                .into_iter()
                .find(|name| !name.is_empty())
                .unwrap_or("Window")
                .to_owned();
            png = bytes;
            temp_ready = ready;
            active = Some(window);
        } else {
            #[cfg(target_os = "linux")]
            {
                let linux = self.platform.linux().ok_or_else(|| fail(Operation::Unsupported))?;
                let options = super::linux::capture::FeedbackOptions {
                    flash: settings.flash,
                    animate: settings.animations && self.platform.animations_allowed(),
                };
                let snapshot = super::linux::capture::capture(
                    &linux.app_id,
                    &linux.env,
                    &linux.connect,
                    Some(options),
                    &linux.kde,
                    &linux.hyprland,
                )
                .await
                .map_err(|error| match error {
                    super::linux::session::CaptureError::SetupRequired(_) => fail(Operation::SetupRequired),
                    super::linux::session::CaptureError::Failed(_) => fail(Operation::Capture),
                })?;
                let snapshot = match snapshot {
                    Some(snapshot) => snapshot,
                    None => super::linux::capture::pick(&linux.connect)
                        .await
                        .map_err(|_| fail(Operation::NoWindowSelected))?,
                };
                if let Some(feedback) = &snapshot.feedback {
                    self.inner().feedback = Some((id.clone(), feedback.clone()));
                    linux_feedback = Some(feedback.clone());
                }
                linux_window = snapshot.window.map(|w| LinuxWindow {
                    title: w.title,
                    app_name: w.app_name,
                    app_identifier: w.app_identifier,
                    process_id: w.process_id,
                    bounds: Rect::new(w.bounds.x as f64, w.bounds.y as f64, w.bounds.width as f64, w.bounds.height as f64),
                    client_bounds: w
                        .client_bounds
                        .map(|b| Rect::new(b.x as f64, b.y as f64, b.width as f64, b.height as f64)),
                    accessibility_bounds_reliable: !w.accessibility_bounds_unreliable,
                });
                source_name = linux_window
                    .as_ref()
                    .map(|w| w.title.clone())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Active window".into());
                png = snapshot.png;
                temp_ready = false;
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = settings;
                return Err(fail(Operation::Unsupported));
            }
        }
        let identity = match (&active, &linux_window) {
            (Some(active), _) => Some(Identity {
                title: active.title.clone(),
                bounds: active.bounds,
                client_bounds: None,
                process_id: active.process_id,
                bundle_id: active.bundle_id.clone(),
                accessibility_bounds_reliable: true,
            }),
            (None, Some(window)) if window.process_id != 0 => Some(Identity {
                title: window.title.clone(),
                bounds: window.bounds,
                client_bounds: window.client_bounds,
                process_id: window.process_id,
                bundle_id: None,
                accessibility_bounds_reliable: window.accessibility_bounds_reliable,
            }),
            _ => None,
        };
        let context = match identity.filter(|_| settings.include_accessibility) {
            Some(identity) => {
                let fallback = identity.bounds;
                let (width, height) = super::image::png_size(&png).unwrap_or((
                    (fallback.width.round() as u32).max(1),
                    (fallback.height.round() as u32).max(1),
                ));
                let read = self.platform.read_accessibility(Request {
                    active: identity,
                    source_title: source_name.clone(),
                    image_size: ImageSize { width, height },
                });
                read.started.wait().await;
                Some(read.result)
            }
            None => None,
        };
        if let Some(reveal) = reveal {
            reveal.await;
        }
        #[cfg(target_os = "linux")]
        let mut animation_started = None;
        #[cfg(not(target_os = "linux"))]
        let animation_started: Option<bool> = None;
        #[cfg(target_os = "linux")]
        if let (Some(feedback), Some(window)) = (&linux_feedback, &destination) {
            self.hooks.reveal().await;
            if let Err(error) = feedback.activate(window.title.clone()).await {
                eprintln!("The compositor could not activate T3 Code after the snapshot: {error}");
            }
            animation_started = Some(feedback.animation_started());
        }
        #[cfg(target_os = "linux")]
        if let (Some(feedback), None) = (&linux_feedback, &destination) {
            animation_started = Some(feedback.animation_started());
        }
        let animation_started = match animation_started {
            Some(started) => started,
            None => {
                self.show_capture_feedback(&id, &png, settings, active.as_ref(), destination.map(|d| d.bounds))
                    .await
            }
        };
        if animation_started {
            self.hooks.emit(Event::Started(id.clone()));
        } else {
            self.hooks.activate();
        }
        Ok(Prepared {
            id,
            captured_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            source_name,
            active,
            linux_window,
            context,
            png,
            temp_ready,
        })
    }

    /// `showCaptureFeedback`: the overlay flight on macOS and Windows, else the flash alone.
    async fn show_capture_feedback(
        &self,
        id: &str,
        png: &[u8],
        settings: &Settings,
        active: Option<&ActiveWindow>,
        destination: Option<Rect>,
    ) -> bool {
        // Wayland does not let this client position overlays on another app's window.
        if self.platform.os() == Os::Linux {
            return false;
        }
        let Some(bounds) = active.map(|a| self.platform.overlay_bounds(a)) else {
            return false;
        };
        let animations = settings.animations && self.platform.animations_allowed();
        if animations
            && self
                .hooks
                .begin_transition(id.to_owned(), bounds, Arc::new(png.to_vec()), settings.flash, destination)
                .await
        {
            return true;
        }
        if animations {
            self.hooks.dispose_feedback();
        }
        if settings.flash {
            self.hooks.flash(bounds, animations).await;
        }
        false
    }

    async fn persist(&self, prepared: Prepared) -> Result<(), Operation> {
        let context = match prepared.context {
            Some(read) => read.wait().await,
            None => None,
        };
        let icon = self.platform.app_icon(prepared.active.clone()).await;
        let os = self.platform.os();
        let app_name = {
            let name = prepared
                .active
                .as_ref()
                .map(|a| a.owner_name.trim().to_owned())
                .filter(|n| !n.is_empty())
                .or_else(|| prepared.linux_window.as_ref().map(|w| w.app_name.trim().to_owned()).filter(|n| !n.is_empty()))
                .or_else(|| Some(prepared.source_name.trim().to_owned()).filter(|n| !n.is_empty()))
                .unwrap_or_else(|| "Window".into());
            if os == Os::Windows && prepared.active.is_some() {
                let stripped = strip_exe(&name);
                if stripped.is_empty() { name } else { stripped }
            } else {
                name
            }
        };
        let title = prepared
            .active
            .as_ref()
            .map(|a| a.title.trim().to_owned())
            .filter(|t| !t.is_empty())
            .or_else(|| prepared.linux_window.as_ref().map(|w| w.title.trim().to_owned()).filter(|t| !t.is_empty()))
            .unwrap_or_else(|| prepared.source_name.clone());
        let identifier = if os == Os::Mac {
            prepared.active.as_ref().and_then(|a| a.bundle_id.clone())
        } else {
            prepared.linux_window.as_ref().map(|w| w.app_identifier.clone())
        };
        let pending = Pending {
            id: prepared.id.clone(),
            name: format!("window-{}.png", prepared.captured_at.replace(':', "-")),
            mime_type: "image/png".into(),
            size_bytes: prepared.png.len() as u64,
            source: Source {
                kind: "snap-shot".into(),
                captured_at: prepared.captured_at,
                app_name: accessibility::bounded_quiet(Some(&app_name), 255).unwrap_or_else(|| "Window".into()),
                window_title: accessibility::bounded_quiet(Some(&title), 1_000).unwrap_or_default(),
                accessible_text: context.as_ref().and_then(|c| c.accessible_text.clone()),
                accessibility: context.and_then(|c| c.accessibility),
                app_identifier: accessibility::bounded_quiet(identifier.as_deref(), 255),
                app_icon_data_url: icon,
            },
        };
        let (store, png, ready) = (self.store.clone(), prepared.png, prepared.temp_ready);
        runtime::unblock(move || store.persist(&pending, &png, ready))
            .await
            .map_err(|_| Operation::Capture)
    }

    pub async fn list_pending(&self) -> Result<Vec<Pending>, Operation> {
        let store = self.store.clone();
        runtime::unblock(move || store.list()).await.map_err(|_| Operation::ListPending)
    }

    pub async fn read(&self, id: &str) -> Result<(Pending, Vec<u8>), Operation> {
        let (store, id) = (self.store.clone(), id.to_owned());
        runtime::unblock(move || store.read(&id)).await.map_err(|_| Operation::Read)
    }

    pub async fn acknowledge(&self, id: &str) -> Result<(), Operation> {
        #[cfg(target_os = "linux")]
        {
            let feedback = {
                let inner = self.inner();
                inner.feedback.as_ref().filter(|(current, _)| current == id).map(|(_, f)| f.clone())
            };
            if let Some(feedback) = feedback {
                feedback.complete().await;
                let mut inner = self.inner();
                if inner.feedback.as_ref().is_some_and(|(current, _)| current == id) {
                    inner.feedback = None;
                }
            }
        }
        self.hooks.complete_transition(id.to_owned()).await;
        let (store, id) = (self.store.clone(), id.to_owned());
        runtime::unblock(move || store.acknowledge(&id)).await.map_err(|_| Operation::Acknowledge)
    }

    pub async fn set_animation_destination(&self, id: &str, destination: Destination) {
        #[cfg(target_os = "linux")]
        {
            let feedback = {
                let inner = self.inner();
                inner.feedback.as_ref().filter(|(current, _)| current == id).map(|(_, f)| f.clone())
            };
            if let (Some(feedback), Some(frame)) = (feedback, destination.relative_frame) {
                let flown = feedback
                    .animate_to(super::linux::capture::Frame {
                        x: frame.x,
                        y: frame.y,
                        width: frame.width,
                        height: frame.height,
                    })
                    .await;
                if flown.is_err() {
                    self.close_linux_feedback(Some(id));
                }
                return;
            }
        }
        self.hooks.animate_transition(id.to_owned(), destination).await;
    }

    pub fn dismiss_animation(&self, id: &str) {
        self.close_linux_feedback(Some(id));
        self.hooks.dismiss_transition(id);
    }

    /// `state`: the stored state plus what this desktop reports right now.
    pub async fn state(self: &Arc<Self>) -> State {
        let os = self.platform.os();
        let mut state = self.inner().state.clone();
        if state.mode == Mode::Portal {
            #[cfg(target_os = "linux")]
            if let Some(linux) = self.platform.linux() {
                match super::linux::capture::support(&linux.app_id, &linux.env, &linux.connect).await {
                    Ok((backend, feedback)) => {
                        state.linux_backend = Some(backend);
                        state.linux_feedback_available = Some(feedback);
                    }
                    Err(error) => state.message = Some(error.message()),
                }
            }
        } else if os == Os::Mac {
            let settings = self.settings();
            let permissions = self.platform.mac_permissions();
            let message = settings
                .enabled
                .then(|| mac_permission_message(permissions, settings.include_accessibility))
                .flatten();
            let recovered = message.is_none()
                && state
                    .message
                    .as_deref()
                    .is_some_and(|m| [MAC_SCREEN_MESSAGE, MAC_ACCESSIBILITY_MESSAGE, MAC_BOTH_MESSAGE].contains(&m));
            if recovered {
                let _guard = self.configuring.lock().await;
                self.apply_settings(settings, None, true).await;
                state = self.inner().state.clone();
            }
            state.mac_permissions = Some(permissions);
            if let Some(message) = message {
                state.message = Some(message.into());
            }
        } else if os == Os::Windows {
            state.windows = true;
        }
        #[cfg(target_os = "linux")]
        self.linux_state(&mut state).await;
        state.shortcut_verified = Some(self.inner().shortcut_verified);
        state
    }

    #[cfg(target_os = "linux")]
    async fn linux_state(&self, state: &mut State) {
        use super::linux::{gnome, session};
        let Some(linux) = self.platform.linux() else { return };
        if state.mode == Mode::Portal {
            state.linux_desktop = session::linux_desktop(&linux.env).and_then(LinuxDesktop::parse);
            if session::is_gnome(&linux.env)
                && let Ok(bus) = (linux.connect)().await
            {
                let setup = gnome::Setup::new(linux.gnome.clone(), bus);
                state.gnome_extension = Some(setup.state().await);
                setup.close();
            }
        }
        if state.linux_backend == Some(Backend::Kde) {
            let helper = linux.kde.state().await;
            state.linux_feedback_available =
                Some(helper.status == HelperStatus::Ready && helper.feedback_available == Some(true));
            state.kde_helper = Some(helper);
        }
        if state.linux_backend == Some(Backend::Hyprland) {
            let helper = linux.hyprland.state().await;
            state.linux_feedback_available =
                Some(helper.status == HelperStatus::Ready && helper.feedback_available == Some(true));
            state.hyprland_helper = Some(helper);
            let (binding, path) = super::linux::hyprland::shortcut(&linux.app_id, &linux.home, &linux.env);
            state.shortcut_binding = Some(binding);
            state.shortcut_config_path = Some(path.to_string_lossy().into_owned());
        }
        if let Some(portal) = self.inner().portal.clone() {
            let portal = portal.state();
            state.shortcut_registered = portal.registered;
            state.shortcut_pending = Some(portal.pending);
            state.shortcut_message = portal.message;
            if portal.action_registered.is_some() {
                state.shortcut_action_registered = portal.action_registered;
            }
            if portal.can_retry.is_some() {
                state.shortcut_can_retry = portal.can_retry;
            }
            if portal.label.is_some() {
                state.shortcut_label = portal.label;
            }
        }
        if state.linux_backend == Some(Backend::Niri) {
            state.shortcut_config_path =
                Some(super::config::niri_config_path(&linux.home, &linux.env).to_string_lossy().into_owned());
        }
    }

    /// `requestPermissions` (macOS).
    pub async fn request_permissions(self: &Arc<Self>, include_accessibility: bool) {
        if self.platform.os() != Os::Mac {
            return;
        }
        let _guard = self.configuring.lock().await;
        self.platform.request_mac_permissions(include_accessibility).await;
    }

    /// `setup`.
    pub async fn setup(self: &Arc<Self>, action: SetupAction) -> Result<(), String> {
        let _guard = self.configuring.lock().await;
        use SetupAction::*;
        let os = self.platform.os();
        match action {
            TestMacCapture | AllowScreenRecording | AllowAccessibility => {
                if os != Os::Mac {
                    return Err(setup_error(action, SetupReason::Unsupported));
                }
                return self.platform.mac_setup(action).await;
            }
            RetryShortcut => {}
            _ => {
                #[cfg(target_os = "linux")]
                return self.linux_setup(action).await;
                #[cfg(not(target_os = "linux"))]
                return Err(setup_error(action, SetupReason::Unsupported));
            }
        }
        #[cfg(target_os = "linux")]
        {
            let portal = self.inner().portal.clone();
            if let Some(portal) = portal
                && portal.has_session()
                && !portal.state().pending
            {
                return portal.configure().await.map_err(|_| setup_error(action, SetupReason::ShortcutPermissions));
            }
        }
        let settings = self.settings();
        self.apply_settings(settings, None, true).await;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    async fn linux_setup(&self, action: SetupAction) -> Result<(), String> {
        use super::linux::{gnome, session};
        use SetupAction::*;
        let unsupported = || setup_error(action, SetupReason::Unsupported);
        let failed = || setup_error(action, SetupReason::Failed);
        let linux = self.platform.linux().ok_or_else(unsupported)?;
        let portal = self.platform.mode() == Mode::Portal;
        match action {
            InstallKdeHelper | RemoveKdeHelper => {
                if !portal || !session::is_kde(&linux.env) {
                    return Err(unsupported());
                }
                linux.kde.perform(action == RemoveKdeHelper).await.map_err(|_| failed())
            }
            InstallHyprlandHelper | RemoveHyprlandHelper => {
                if !portal || !session::is_hyprland(&linux.env) {
                    return Err(unsupported());
                }
                linux.hyprland.perform(action == RemoveHyprlandHelper).map_err(|_| failed())
            }
            InstallExtension | EnableExtension | DisableExtension => {
                if !portal || !session::is_gnome(&linux.env) {
                    return Err(unsupported());
                }
                let bus = (linux.connect)().await.map_err(|_| failed())?;
                let setup = gnome::Setup::new(linux.gnome.clone(), bus);
                let result = setup
                    .perform(match action {
                        InstallExtension => gnome::GnomeAction::Install,
                        EnableExtension => gnome::GnomeAction::Enable,
                        _ => gnome::GnomeAction::Disable,
                    })
                    .await;
                setup.close();
                result.map_err(|_| failed())
            }
            _ => Err(unsupported()),
        }
    }

    #[cfg(target_os = "linux")]
    fn config_desktop(&self, apply: bool) -> Result<(super::config::Desktop, &super::linux_platform::Linux), String> {
        use super::linux::session;
        let unsupported = || "Config setup requires a Niri or Hyprland session.".to_owned();
        let linux = self.platform.linux().ok_or_else(unsupported)?;
        let _ = apply;
        if self.platform.mode() == Mode::Portal {
            if session::niri_socket(&linux.env).is_some() {
                return Ok((super::config::Desktop::Niri, linux));
            }
            if session::is_hyprland(&linux.env) {
                return Ok((super::config::Desktop::Hyprland, linux));
            }
        }
        Err(unsupported())
    }

    /// `previewConfig`; `selected` is a config file the user chose.
    #[cfg(target_os = "linux")]
    pub async fn preview_config(&self, request: ConfigRequest, selected: Option<PathBuf>) -> Result<ConfigPreview, String> {
        let (desktop, linux) = self.config_desktop(false)?;
        let path = selected.unwrap_or_else(|| match desktop {
            super::config::Desktop::Niri => super::config::niri_config_path(&linux.home, &linux.env),
            super::config::Desktop::Hyprland => super::linux::hyprland::shortcut(&linux.app_id, &linux.home, &linux.env).1,
        });
        linux
            .config
            .preview(
                super::config::Target {
                    desktop,
                    path,
                    app_id: linux.app_id.clone(),
                },
                request,
            )
            .await
            .map_err(|cause| config_error(false, Some(&cause)))
    }

    #[cfg(target_os = "linux")]
    pub async fn apply_config(&self, id: &str) -> Result<ConfigApplied, String> {
        let (desktop, linux) = self.config_desktop(true)?;
        let applied = linux.config.apply(id, desktop).await.map_err(|cause| config_error(true, Some(&cause)))?;
        if applied.backup_path.is_some() {
            self.inner().shortcut_verified = false;
        }
        Ok(applied)
    }

    #[cfg(not(target_os = "linux"))]
    pub async fn preview_config(&self, _: ConfigRequest, _: Option<PathBuf>) -> Result<ConfigPreview, String> {
        Err("Config setup requires a Niri or Hyprland session.".into())
    }

    #[cfg(not(target_os = "linux"))]
    pub async fn apply_config(&self, _: &str) -> Result<ConfigApplied, String> {
        Err("Config setup requires a Niri or Hyprland session.".into())
    }

    pub fn close(&self) {
        let mut inner = self.inner();
        self.release_shortcut(&mut inner);
        drop(inner);
        self.hooks.dispose_feedback();
        self.close_linux_feedback(None);
        self.platform.close();
    }
}

#[cfg(target_os = "linux")]
struct NiriRegistration(Mutex<Option<super::linux::niri_shortcut::Endpoint>>);

#[cfg(target_os = "linux")]
impl Registration for NiriRegistration {
    fn release(&self) {
        if let Ok(mut endpoint) = self.0.lock()
            && let Some(endpoint) = endpoint.take()
        {
            endpoint.close();
        }
    }
}

/// `appName.replace(/\.exe$/i, "")`.
fn strip_exe(name: &str) -> String {
    if name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".exe") {
        name[..name.len() - 4].trim().to_owned()
    } else {
        name.to_owned()
    }
}
