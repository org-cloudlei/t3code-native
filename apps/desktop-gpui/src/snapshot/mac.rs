//! Capture on macOS: the frontmost window by CGWindowList (`ActiveWindow.ts`), `screencapture`
//! (`MacSnapShot.ts`), Carbon hotkeys for key chords, the modifier-pair poller
//! (`MacModifierPairShortcutProcess.ts`), Screen Recording and Accessibility, and app icons.

use super::accessibility::Request;
use super::helper::{self, AccessibilityRead, Pool};
use super::service::{ActiveWindow, Os, Platform, Registration, Trigger};
use super::shortcut::Modifier;
use super::state::{Availability, MacPermissions, Mode, SetupAction};
use crate::model::keybindings::Shortcut;
use futures_lite::future::Boxed as BoxFuture;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const SCREEN_RECORDING_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
const ACCESSIBILITY_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceCounterForEventType(state: i32, kind: u32) -> u32;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
}

#[repr(C)]
struct DispatchQueue {
    _private: [u8; 0],
}

unsafe extern "C" {
    static _dispatch_main_q: DispatchQueue;
    fn dispatch_sync_f(queue: *const DispatchQueue, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn pthread_main_np() -> i32;
}

/// Runs `work` on the main thread, where AppKit and Carbon expect to be called.
fn on_main<T: Send, F: FnOnce() -> T + Send>(work: F) -> T {
    if unsafe { pthread_main_np() } != 0 {
        return work();
    }
    struct Job<F, T> {
        work: Option<F>,
        result: Option<T>,
    }
    extern "C" fn run<F: FnOnce() -> T, T>(context: *mut c_void) {
        let job = unsafe { &mut *(context as *mut Job<F, T>) };
        if let Some(work) = job.work.take() {
            job.result = Some(work());
        }
    }
    let mut job: Job<F, T> = Job {
        work: Some(work),
        result: None,
    };
    unsafe {
        dispatch_sync_f(
            &raw const _dispatch_main_q,
            &mut job as *mut Job<F, T> as *mut c_void,
            run::<F, T>,
        );
    }
    job.result.unwrap_or_else(|| unreachable!("the main queue ran the job"))
}

fn open_url(url: &str) {
    let _ = std::process::Command::new("/usr/bin/open").arg(url).spawn();
}

fn screen_recording() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

fn accessibility(prompt: bool) -> bool {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    if !prompt {
        return unsafe { AXIsProcessTrusted() };
    }
    on_main(|| unsafe {
        let key = objc2_foundation::NSString::from_str("AXTrustedCheckOptionPrompt");
        let yes: *mut AnyObject = msg_send![class!(NSNumber), numberWithBool: true];
        let options: *mut AnyObject = msg_send![class!(NSDictionary), dictionaryWithObject: yes, forKey: &*key];
        AXIsProcessTrustedWithOptions(options as *const c_void)
    })
}

/// `requestMacScreenCapturePermission`: the message to show, or `None` once granted.
fn request_screen_recording() -> Option<String> {
    if screen_recording() {
        return None;
    }
    if unsafe { CGRequestScreenCaptureAccess() } {
        return None;
    }
    open_url(SCREEN_RECORDING_URL);
    Some(super::service::MAC_SCREEN_MESSAGE.into())
}

// ---- Carbon hotkeys -------------------------------------------------------------------------

type OsStatus = i32;
type EventRef = *mut c_void;
type EventTarget = *mut c_void;
type EventHotKey = *mut c_void;

#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

type Handler = extern "C" fn(*mut c_void, EventRef, *mut c_void) -> OsStatus;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTarget;
    fn InstallEventHandler(
        target: EventTarget,
        handler: Handler,
        count: u32,
        list: *const EventTypeSpec,
        data: *mut c_void,
        out: *mut *mut c_void,
    ) -> OsStatus;
    fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: EventTarget,
        options: u32,
        out: *mut EventHotKey,
    ) -> OsStatus;
    fn UnregisterEventHotKey(hotkey: EventHotKey) -> OsStatus;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        kind: u32,
        actual: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> OsStatus;
}

const SIGNATURE: u32 = u32::from_be_bytes(*b"T3sn");

fn hotkeys() -> &'static Mutex<HashMap<u32, Trigger>> {
    static HOTKEYS: OnceLock<Mutex<HashMap<u32, Trigger>>> = OnceLock::new();
    HOTKEYS.get_or_init(Mutex::default)
}

extern "C" fn hotkey_pressed(_: *mut c_void, event: EventRef, _: *mut c_void) -> OsStatus {
    let mut id = EventHotKeyId::default();
    let status = unsafe {
        GetEventParameter(
            event,
            u32::from_be_bytes(*b"----"),
            u32::from_be_bytes(*b"hkid"),
            std::ptr::null_mut(),
            std::mem::size_of::<EventHotKeyId>(),
            std::ptr::null_mut(),
            &mut id as *mut EventHotKeyId as *mut c_void,
        )
    };
    if status == 0
        && id.signature == SIGNATURE
        && let Some(trigger) = hotkeys().lock().ok().and_then(|keys| keys.get(&id.id).cloned())
    {
        trigger();
    }
    0
}

fn install_handler() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    *INSTALLED.get_or_init(|| {
        on_main(|| unsafe {
            let spec = EventTypeSpec {
                class: u32::from_be_bytes(*b"keyb"),
                kind: 5,
            };
            InstallEventHandler(
                GetApplicationEventTarget(),
                hotkey_pressed,
                1,
                &spec,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
        })
    })
}

/// US virtual key codes (`kVK_*`).
fn key_code(key: &str) -> Option<u32> {
    let code = match key {
        "a" => 0x00, "s" => 0x01, "d" => 0x02, "f" => 0x03, "h" => 0x04, "g" => 0x05, "z" => 0x06,
        "x" => 0x07, "c" => 0x08, "v" => 0x09, "b" => 0x0B, "q" => 0x0C, "w" => 0x0D, "e" => 0x0E,
        "r" => 0x0F, "y" => 0x10, "t" => 0x11, "1" => 0x12, "2" => 0x13, "3" => 0x14, "4" => 0x15,
        "6" => 0x16, "5" => 0x17, "=" => 0x18, "9" => 0x19, "7" => 0x1A, "-" => 0x1B, "8" => 0x1C,
        "0" => 0x1D, "]" => 0x1E, "o" => 0x1F, "u" => 0x20, "[" => 0x21, "i" => 0x22, "p" => 0x23,
        "enter" => 0x24, "l" => 0x25, "j" => 0x26, "'" => 0x27, "k" => 0x28, ";" => 0x29, "\\" => 0x2A,
        "," => 0x2B, "/" => 0x2C, "n" => 0x2D, "m" => 0x2E, "." => 0x2F, "tab" => 0x30, " " => 0x31,
        "`" => 0x32, "backspace" => 0x33, "escape" => 0x35, "f17" => 0x40, "f18" => 0x4F, "f19" => 0x50,
        "f20" => 0x5A, "f5" => 0x60, "f6" => 0x61, "f7" => 0x62, "f3" => 0x63, "f8" => 0x64, "f9" => 0x65,
        "f11" => 0x67, "f13" => 0x69, "f16" => 0x6A, "f14" => 0x6B, "f10" => 0x6D, "f12" => 0x6F,
        "f15" => 0x71, "home" => 0x73, "pageup" => 0x74, "delete" => 0x75, "f4" => 0x76, "end" => 0x77,
        "f2" => 0x78, "pagedown" => 0x79, "f1" => 0x7A, "arrowleft" => 0x7B, "arrowright" => 0x7C,
        "arrowdown" => 0x7D, "arrowup" => 0x7E,
        _ => return None,
    };
    Some(code)
}

fn carbon_modifiers(chord: &Shortcut) -> u32 {
    let mut modifiers = 0;
    if chord.modifier || chord.meta {
        modifiers |= 0x0100;
    }
    if chord.shift {
        modifiers |= 0x0200;
    }
    if chord.alt {
        modifiers |= 0x0800;
    }
    if chord.ctrl {
        modifiers |= 0x1000;
    }
    modifiers
}

struct HotKey {
    id: u32,
    reference: usize,
}

impl Registration for HotKey {
    fn release(&self) {
        let (id, reference) = (self.id, self.reference);
        if let Ok(mut keys) = hotkeys().lock() {
            keys.remove(&id);
        }
        on_main(move || unsafe {
            UnregisterEventHotKey(reference as EventHotKey);
        });
    }
}

fn register(chord: &Shortcut, trigger: Trigger) -> Option<HotKey> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let code = key_code(&chord.key)?;
    if !install_handler() {
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::AcqRel);
    let modifiers = carbon_modifiers(chord);
    let reference = on_main(move || unsafe {
        let mut out: EventHotKey = std::ptr::null_mut();
        let status = RegisterEventHotKey(
            code,
            modifiers,
            EventHotKeyId { signature: SIGNATURE, id },
            GetApplicationEventTarget(),
            0,
            &mut out,
        );
        (status == 0).then_some(out as usize)
    })?;
    if let Ok(mut keys) = hotkeys().lock() {
        keys.insert(id, trigger);
    }
    Some(HotKey { id, reference })
}

// ---- Modifier pairs -------------------------------------------------------------------------

/// `MAC_MODIFIER_PAIR_DEVICE_MASKS`: the left and right device bits of each modifier.
fn device_masks(modifier: Modifier) -> (u64, u64) {
    match modifier {
        Modifier::Shift => (0x2, 0x4),
        Modifier::Control => (0x1, 0x2000),
        Modifier::Alt => (0x20, 0x40),
        Modifier::Meta => (0x8, 0x10),
    }
}

/// Both keys of the pair are down right now (the settings recorder).
pub fn pair_held(modifier: Modifier) -> bool {
    let (left, right) = device_masks(modifier);
    let flags = unsafe { CGEventSourceFlagsState(0) };
    flags & (left | right) == left | right
}

struct Poller(Arc<AtomicBool>);

impl Registration for Poller {
    fn release(&self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Observing both modifiers of a pair needs no Input Monitoring grant only when sampled, so the
/// pair is sampled every 50ms while this shortcut is set. A key typed since the pair was last
/// fully up means rolled Shifts for capitals, not a deliberate press.
fn start_poller(modifier: Modifier, trigger: Trigger) -> Poller {
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let (left, right) = device_masks(modifier);
    let both = left | right;
    let _ = std::thread::Builder::new()
        .name("snapshot-modifier-pair".into())
        .spawn(move || {
            let key_downs = || unsafe { CGEventSourceCounterForEventType(0, 10) };
            let mut active = false;
            let mut idle_key_downs = key_downs();
            while !stopped.load(Ordering::Acquire) {
                let flags = unsafe { CGEventSourceFlagsState(0) };
                let pressed = flags & both == both;
                if pressed && !active && key_downs() == idle_key_downs {
                    trigger();
                }
                active = pressed;
                if flags & both == 0 {
                    idle_key_downs = key_downs();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    Poller(stop)
}

// ---- Capture --------------------------------------------------------------------------------

async fn run(program: &str, args: Vec<String>, timeout: Duration) -> Result<String, (Option<i32>, bool)> {
    let output = async_process::Command::new(program)
        .args(&args)
        .stdin(async_process::Stdio::null())
        .stdout(async_process::Stdio::piped())
        .stderr(async_process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match super::runtime::timeout(timeout, output).await {
        None => Err((None, true)),
        Some(Err(_)) => Err((None, false)),
        Some(Ok(output)) if output.status.success() => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Some(Ok(output)) => Err((output.status.code(), false)),
    }
}

async fn active_window() -> Result<Option<ActiveWindow>, (Option<i32>, bool)> {
    let output = run(
        "/usr/bin/osascript",
        vec!["-l".into(), "JavaScript".into(), "-e".into(), super::active_window::MAC_LOOKUP_SCRIPT.into()],
        Duration::from_secs(5),
    )
    .await?;
    super::active_window::pick_mac_window(&output).map_err(|_| (None, false))
}

/// `captureMacWindowSnapshot`: the window's PNG within `max`, left at `path`.
async fn capture(active: &ActiveWindow, path: PathBuf, max: (u32, u32)) -> Result<Vec<u8>, (Option<i32>, bool)> {
    run(
        "/usr/sbin/screencapture",
        vec![
            "-l".into(),
            active.id.to_string(),
            "-o".into(),
            "-x".into(),
            "-t".into(),
            "png".into(),
            path.to_string_lossy().into_owned(),
        ],
        Duration::from_secs(15),
    )
    .await?;
    super::runtime::unblock(move || {
        let png = std::fs::read(&path).map_err(|_| (None, false))?;
        let fitted = super::image::fit_png(png.clone(), max).map_err(|_| (None, false))?;
        if fitted != png {
            std::fs::write(&path, &fitted).map_err(|_| (None, false))?;
        }
        Ok(fitted)
    })
    .await
}

/// The app bundle's icon as a 64px PNG data URL (`snapShotIconDataUrl`).
fn app_icon(path: &str) -> Option<String> {
    use base64::Engine;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    if path.is_empty() {
        return None;
    }
    let path = path.to_owned();
    let png = on_main(move || unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let path = objc2_foundation::NSString::from_str(&path);
        let image: *mut AnyObject = msg_send![workspace, iconForFile: &*path];
        if image.is_null() {
            return None;
        }
        let tiff: *mut AnyObject = msg_send![image, TIFFRepresentation];
        if tiff.is_null() {
            return None;
        }
        let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff];
        if rep.is_null() {
            return None;
        }
        let properties: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
        let data: *mut AnyObject = msg_send![rep, representationUsingType: 4usize, properties: properties];
        if data.is_null() {
            return None;
        }
        let length: usize = msg_send![data, length];
        let bytes: *const u8 = msg_send![data, bytes];
        (!bytes.is_null()).then(|| std::slice::from_raw_parts(bytes, length).to_vec())
    })?;
    let icon = ::image::load_from_memory(&png).ok()?.resize_exact(64, 64, ::image::imageops::FilterType::Lanczos3);
    let png = super::image::encode(&icon).ok()?;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    ))
}

/// `DesktopSnapShotSetupError` for `test-mac-capture`.
fn test_failure(step_find: bool, failure: Option<(Option<i32>, bool)>) -> String {
    let summary = "Could not capture a test snapshot.";
    let Some((code, timed_out)) = failure else {
        return format!("{summary} No window is available to capture.");
    };
    let (task, command) = if step_find {
        ("Finding the front window", "osascript")
    } else {
        ("Capturing the window", "screencapture")
    };
    let failure = match (timed_out, code) {
        (true, _) => format!("{task} timed out."),
        (false, Some(code)) => format!("{task} failed: {command} exited with code {code}."),
        _ => format!("{task} failed."),
    };
    // macOS can report both permissions as allowed while they belong to another install.
    format!(
        "{summary} {failure} macOS grants Screen Recording and Accessibility to each app separately. In System Settings, open Privacy & Security and check that \"T3 Code\" is allowed for both."
    )
}

pub struct MacPlatform {
    accessibility: Pool,
}

impl MacPlatform {
    pub fn new() -> Self {
        MacPlatform {
            accessibility: Pool::new(helper::Kind::Accessibility, Arc::new(helper::SelfSpawner)),
        }
    }
}

impl Platform for MacPlatform {
    fn os(&self) -> Os {
        Os::Mac
    }

    fn mode(&self) -> Mode {
        Mode::Direct
    }

    fn animations_allowed(&self) -> bool {
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        !on_main(|| unsafe {
            let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            let reduce: bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
            reduce
        })
    }

    fn active_window(&self) -> BoxFuture<Result<Option<ActiveWindow>, String>> {
        Box::pin(async { active_window().await.map_err(|_| "Could not find the front window.".to_owned()) })
    }

    fn capture_window(&self, active: ActiveWindow, max: (u32, u32), temp: PathBuf) -> BoxFuture<Result<(Vec<u8>, bool), String>> {
        Box::pin(async move {
            capture(&active, temp, max)
                .await
                .map(|png| (png, true))
                .map_err(|_| "macOS returned an invalid snapshot.".to_owned())
        })
    }

    fn app_icon(&self, active: Option<ActiveWindow>) -> BoxFuture<Option<String>> {
        Box::pin(async move { super::runtime::unblock(move || active.and_then(|a| app_icon(&a.path))).await })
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

    fn register_chord(&self, chord: &Shortcut, trigger: Trigger) -> Option<Box<dyn Registration>> {
        register(chord, trigger).map(|hotkey| Box::new(hotkey) as Box<dyn Registration>)
    }

    fn probe_chord(&self, chord: &Shortcut) -> Availability {
        if key_code(&chord.key).is_none() {
            return Availability::no("The system could not register this shortcut.");
        }
        match register(chord, Arc::new(|| {})) {
            Some(hotkey) => {
                hotkey.release();
                Availability::yes(None)
            }
            None => Availability::no("This shortcut is already used by the system or another app."),
        }
    }

    fn start_pair(&self, modifier: Modifier, trigger: Trigger, _: Trigger) -> BoxFuture<Result<Box<dyn Registration>, String>> {
        let poller = start_poller(modifier, trigger);
        Box::pin(async move { Ok(Box::new(poller) as Box<dyn Registration>) })
    }

    fn mac_permissions(&self) -> MacPermissions {
        MacPermissions {
            screen_recording: screen_recording(),
            accessibility: accessibility(false),
        }
    }

    fn request_mac_permissions(&self, include_accessibility: bool) -> BoxFuture<Option<String>> {
        Box::pin(async move {
            let granted = !include_accessibility || accessibility(true);
            let screen = request_screen_recording();
            if !screen_recording() {
                open_url(SCREEN_RECORDING_URL);
            } else if include_accessibility && !accessibility(false) {
                open_url(ACCESSIBILITY_URL);
            }
            match (granted, screen) {
                (false, Some(_)) => Some(super::service::MAC_BOTH_MESSAGE.into()),
                (false, None) => Some(super::service::MAC_ACCESSIBILITY_MESSAGE.into()),
                (true, screen) => screen,
            }
        })
    }

    fn mac_setup(&self, action: SetupAction) -> BoxFuture<Result<(), String>> {
        Box::pin(async move {
            match action {
                SetupAction::TestMacCapture => {
                    let active = active_window().await.map_err(|failure| test_failure(true, Some(failure)))?;
                    let active = active.ok_or_else(|| test_failure(true, None))?;
                    let directory = std::env::temp_dir().join(format!("t3-snapshot-test-{}", uuid::Uuid::new_v4().simple()));
                    std::fs::create_dir_all(&directory).map_err(|_| "Could not capture a test snapshot.".to_owned())?;
                    let max = (
                        (active.bounds.width.max(1.) as u32).min(2_560),
                        (active.bounds.height.max(1.) as u32).min(1_600),
                    );
                    let result = capture(&active, directory.join("test.png"), max).await;
                    let _ = std::fs::remove_dir_all(&directory);
                    result.map(|_| ()).map_err(|failure| test_failure(false, Some(failure)))
                }
                SetupAction::AllowScreenRecording => {
                    request_screen_recording();
                    Ok(())
                }
                SetupAction::AllowAccessibility => {
                    if !accessibility(true) && !cfg!(debug_assertions) {
                        open_url(ACCESSIBILITY_URL);
                    }
                    Ok(())
                }
                _ => Err("Test capture requires macOS.".into()),
            }
        })
    }

    fn close(&self) {
        self.accessibility.close();
    }
}

/// Makes a capture overlay click-through and puts it above other apps' windows.
pub fn overlay_window(window: &gpui_kit::Window) {
    use objc2::runtime::AnyObject;
    use objc2::msg_send;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
    let view = handle.ns_view.as_ptr() as *mut AnyObject;
    unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return;
        }
        let _: () = msg_send![ns_window, setIgnoresMouseEvents: true];
        let _: () = msg_send![ns_window, setHasShadow: false];
        // `pop-up-menu` level.
        let _: () = msg_send![ns_window, setLevel: 101isize];
    }
}
