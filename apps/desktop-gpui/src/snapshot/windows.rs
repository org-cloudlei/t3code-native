//! Capture on Windows: the foreground window (`ActiveWindow.ts`), region capture in the helper
//! child (`RegionSnapShot.ts`), `RegisterHotKey` for key chords, Raw Input for modifier pairs
//! (`GlobalShiftShortcutWorker.ts`), and app icons. No extra permissions are involved.

use super::accessibility::{Rect, Request};
use super::helper::{self, AccessibilityRead, Pool, RegionShot};
use super::service::{ActiveWindow, Os, Platform, Registration, Trigger};
use super::shortcut::Modifier;
use super::state::{Availability, MacPermissions, Mode, SetupAction};
use crate::model::keybindings::Shortcut;
use futures_lite::future::Boxed as BoxFuture;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetMessageW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, MSG,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY, WM_INPUT, WM_QUIT,
};
use windows::core::PCWSTR;

/// `WINDOWS_MODIFIER_PAIR_VIRTUAL_KEYS`.
fn pair_keys(modifier: Modifier) -> (i32, i32) {
    match modifier {
        Modifier::Shift => (0xA0, 0xA1),
        Modifier::Control => (0xA2, 0xA3),
        Modifier::Alt => (0xA4, 0xA5),
        Modifier::Meta => (0x5B, 0x5C),
    }
}

fn down(key: i32) -> bool {
    (unsafe { GetAsyncKeyState(key) } as u16) & 0x8000 != 0
}

/// Both keys of the pair are down right now (the settings recorder).
pub fn pair_held(modifier: Modifier) -> bool {
    let (left, right) = pair_keys(modifier);
    down(left) && down(right)
}

fn virtual_key(key: &str) -> Option<u32> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        if c.is_ascii_lowercase() {
            return Some(c.to_ascii_uppercase() as u32);
        }
        if c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x6F + n);
    }
    Some(match key {
        " " => 0x20,
        "enter" => 0x0D,
        "tab" => 0x09,
        "escape" => 0x1B,
        "backspace" => 0x08,
        "delete" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "arrowleft" => 0x25,
        "arrowup" => 0x26,
        "arrowright" => 0x27,
        "arrowdown" => 0x28,
        ";" => 0xBA,
        "=" | "+" => 0xBB,
        "," => 0xBC,
        "-" => 0xBD,
        "." => 0xBE,
        "/" => 0xBF,
        "`" => 0xC0,
        "[" => 0xDB,
        "\\" => 0xDC,
        "]" => 0xDD,
        "'" => 0xDE,
        _ => return None,
    })
}

fn modifiers(chord: &Shortcut) -> HOT_KEY_MODIFIERS {
    let mut modifiers = MOD_NOREPEAT;
    if chord.modifier || chord.ctrl {
        modifiers |= MOD_CONTROL;
    }
    if chord.meta {
        modifiers |= MOD_WIN;
    }
    if chord.alt {
        modifiers |= MOD_ALT;
    }
    if chord.shift {
        modifiers |= MOD_SHIFT;
    }
    modifiers
}

enum Job {
    Register {
        id: i32,
        modifiers: HOT_KEY_MODIFIERS,
        key: u32,
        reply: mpsc::Sender<bool>,
    },
    Unregister(i32),
}

/// A thread with a message queue that owns every registered hotkey.
struct HotKeys {
    thread: u32,
    jobs: Mutex<mpsc::Sender<Job>>,
    triggers: Arc<Mutex<HashMap<i32, Trigger>>>,
}

fn hotkeys() -> Option<&'static HotKeys> {
    static HOTKEYS: OnceLock<Option<HotKeys>> = OnceLock::new();
    HOTKEYS
        .get_or_init(|| {
            let (jobs, inbox) = mpsc::channel::<Job>();
            let (ready, thread) = mpsc::channel();
            let triggers: Arc<Mutex<HashMap<i32, Trigger>>> = Arc::default();
            let fired = triggers.clone();
            std::thread::Builder::new()
                .name("snapshot-hotkeys".into())
                .spawn(move || unsafe {
                    let mut message = MSG::default();
                    let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                    let _ = ready.send(GetCurrentThreadId());
                    while GetMessageW(&mut message, None, 0, 0).as_bool() {
                        if message.message == WM_APP {
                            while let Ok(job) = inbox.try_recv() {
                                match job {
                                    Job::Register { id, modifiers, key, reply } => {
                                        let _ = reply.send(RegisterHotKey(None, id, modifiers, key).is_ok());
                                    }
                                    Job::Unregister(id) => {
                                        let _ = UnregisterHotKey(None, id);
                                    }
                                }
                            }
                        } else if message.message == WM_HOTKEY {
                            let id = message.wParam.0 as i32;
                            if let Some(trigger) = fired.lock().ok().and_then(|t| t.get(&id).cloned()) {
                                trigger();
                            }
                        }
                    }
                })
                .ok()?;
            Some(HotKeys {
                thread: thread.recv_timeout(Duration::from_secs(2)).ok()?,
                jobs: Mutex::new(jobs),
                triggers,
            })
        })
        .as_ref()
}

impl HotKeys {
    fn post(&self, job: Job) -> bool {
        let sent = self.jobs.lock().is_ok_and(|jobs| jobs.send(job).is_ok());
        sent && unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) }.is_ok()
    }

    fn register(&self, chord: &Shortcut, trigger: Trigger) -> Option<i32> {
        static NEXT: AtomicI32 = AtomicI32::new(1);
        let key = virtual_key(&chord.key)?;
        let id = NEXT.fetch_add(1, Ordering::AcqRel);
        let (reply, answer) = mpsc::channel();
        if let Ok(mut triggers) = self.triggers.lock() {
            triggers.insert(id, trigger);
        }
        let registered = self.post(Job::Register {
            id,
            modifiers: modifiers(chord),
            key,
            reply,
        }) && answer.recv_timeout(Duration::from_secs(2)).unwrap_or(false);
        if !registered {
            if let Ok(mut triggers) = self.triggers.lock() {
                triggers.remove(&id);
            }
            return None;
        }
        Some(id)
    }

    fn unregister(&self, id: i32) {
        if let Ok(mut triggers) = self.triggers.lock() {
            triggers.remove(&id);
        }
        self.post(Job::Unregister(id));
    }
}

struct HotKey(i32);

impl Registration for HotKey {
    fn release(&self) {
        if let Some(hotkeys) = hotkeys() {
            hotkeys.unregister(self.0);
        }
    }
}

/// A Raw Input sink for one modifier pair: event-driven, it reads the keys only when one moves.
struct PairHook {
    thread: u32,
}

impl Registration for PairHook {
    fn release(&self) {
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

fn start_pair_hook(modifier: Modifier, trigger: Trigger) -> Result<PairHook, String> {
    use windows::Win32::UI::Input::{
        GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK,
        RegisterRawInputDevices,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};
    let (left, right) = pair_keys(modifier);
    let (ready, started) = mpsc::channel::<Result<u32, String>>();
    std::thread::Builder::new()
        .name("snapshot-modifier-pair".into())
        .spawn(move || unsafe {
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class.as_ptr()),
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            );
            let Ok(window) = window else {
                let _ = ready.send(Err("CreateWindowExW failed".into()));
                return;
            };
            let device = RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x06,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: window,
            };
            if RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32).is_err() {
                let _ = DestroyWindow(window);
                let _ = ready.send(Err("RegisterRawInputDevices failed".into()));
                return;
            }
            let _ = ready.send(Ok(GetCurrentThreadId()));
            let modifier_keys = [0x10u16, 0x11, 0x12, 0xFF, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C];
            let mut active = false;
            // A key typed since the pair was last fully up means rolled Shifts for capitals.
            let mut typed = false;
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                if message.message != WM_INPUT {
                    continue;
                }
                let mut input = RAWINPUT::default();
                let mut size = std::mem::size_of::<RAWINPUT>() as u32;
                let read = GetRawInputData(
                    HRAWINPUT(message.lParam.0 as *mut _),
                    RID_INPUT,
                    Some(&mut input as *mut RAWINPUT as *mut _),
                    &mut size,
                    std::mem::size_of::<RAWINPUTHEADER>() as u32,
                );
                if read == u32::MAX || input.header.dwType != 1 {
                    continue;
                }
                let keyboard = input.data.keyboard;
                if keyboard.Flags & 1 == 0 && !modifier_keys.contains(&keyboard.VKey) {
                    typed = true;
                }
                let (left_down, right_down) = (down(left), down(right));
                let pressed = left_down && right_down;
                if pressed && !active && !typed {
                    trigger();
                }
                active = pressed;
                if !left_down && !right_down {
                    typed = false;
                }
            }
            let _ = DestroyWindow(window);
        })
        .map_err(|e| e.to_string())?;
    let thread = started
        .recv_timeout(Duration::from_secs(2))
        .map_err(|_| "The shortcut helper did not start.".to_owned())??;
    Ok(PairHook { thread })
}

fn active_window() -> Option<ActiveWindow> {
    unsafe {
        let window = GetForegroundWindow();
        if window.0.is_null() {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect).ok()?;
        let mut process_id = 0u32;
        GetWindowThreadProcessId(window, Some(&mut process_id));
        let path = (process_id != 0).then(|| image_path(process_id)).flatten().unwrap_or_default();
        let mut title = [0u16; 1024];
        let length = GetWindowTextW(window, &mut title);
        let title = String::from_utf16_lossy(&title[..length.max(0) as usize]);
        let name = path.rsplit(['\\', '/']).next().unwrap_or("").to_owned();
        Some(ActiveWindow {
            id: window.0 as usize as u64,
            title,
            bounds: Rect::new(
                rect.left as f64,
                rect.top as f64,
                (rect.right - rect.left) as f64,
                (rect.bottom - rect.top) as f64,
            ),
            owner_name: name,
            process_id,
            path,
            bundle_id: None,
        })
    }
}

fn image_path(process_id: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?;
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(process);
        ok.then(|| String::from_utf16_lossy(&buffer[..size as usize]))
    }
}

/// The executable's icon as a 64px PNG data URL (`app.getFileIcon`).
fn app_icon(path: &str) -> Option<String> {
    use base64::Engine;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, SelectObject,
    };
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
    use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx};
    if path.is_empty() {
        return None;
    }
    const SIZE: i32 = 32;
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut info = SHFILEINFOW::default();
        let found = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if found == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let bitmap_info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &bitmap_info, DIB_RGB_COLORS, &mut bits, None, 0);
        let pixels = match bitmap {
            Ok(bitmap) if !bits.is_null() => {
                let previous = SelectObject(dc, bitmap.into());
                let drawn = DrawIconEx(dc, 0, 0, info.hIcon, SIZE, SIZE, 0, None, DI_NORMAL).is_ok();
                let bgra = std::slice::from_raw_parts(bits as *const u8, (SIZE * SIZE * 4) as usize).to_vec();
                SelectObject(dc, previous);
                let _ = DeleteObject(bitmap.into());
                drawn.then_some(bgra)
            }
            _ => None,
        };
        let _ = DeleteDC(dc);
        let _ = DestroyIcon(info.hIcon);
        let mut rgba = pixels?;
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let image = ::image::RgbaImage::from_raw(SIZE as u32, SIZE as u32, rgba)?;
        let icon = ::image::DynamicImage::ImageRgba8(image).resize_exact(64, 64, ::image::imageops::FilterType::Lanczos3);
        let png = super::image::encode(&icon).ok()?;
        Some(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        ))
    }
}

pub struct WindowsPlatform {
    accessibility: Pool,
    region: Pool,
}

impl WindowsPlatform {
    pub fn new() -> Self {
        WindowsPlatform {
            accessibility: Pool::new(helper::Kind::Accessibility, Arc::new(helper::SelfSpawner)),
            region: Pool::new(helper::Kind::Region, Arc::new(helper::SelfSpawner)),
        }
    }
}

impl Platform for WindowsPlatform {
    fn os(&self) -> Os {
        Os::Windows
    }

    fn mode(&self) -> Mode {
        Mode::Direct
    }

    fn animations_allowed(&self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        };
        let mut enabled = windows::core::BOOL(1);
        let read = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(&mut enabled as *mut _ as *mut std::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        read.is_err() || enabled.as_bool()
    }

    fn active_window(&self) -> BoxFuture<Result<Option<ActiveWindow>, String>> {
        Box::pin(async { Ok(active_window()) })
    }

    fn capture_window(&self, active: ActiveWindow, max: (u32, u32), _: PathBuf) -> BoxFuture<Result<(Vec<u8>, bool), String>> {
        let request = serde_json::to_string(&active.bounds).unwrap_or_default();
        let pending = self.region.read(request);
        Box::pin(async move {
            let json = pending.result.wait().await?;
            let shot: RegionShot = serde_json::from_str(&json).map_err(|e| e.to_string())?;
            use base64::Engine;
            let png = base64::engine::general_purpose::STANDARD
                .decode(shot.png)
                .map_err(|e| e.to_string())?;
            let png = super::runtime::unblock(move || super::image::fit_png(png, max)).await?;
            Ok((png, false))
        })
    }

    fn app_icon(&self, active: Option<ActiveWindow>) -> BoxFuture<Option<String>> {
        Box::pin(async move { super::runtime::unblock(move || active.and_then(|a| app_icon(&a.path))).await })
    }

    fn read_accessibility(&self, request: Request) -> AccessibilityRead {
        helper::read_accessibility(&self.accessibility, &request)
    }

    fn warm(&self, accessibility: bool, region: bool) {
        if accessibility {
            self.accessibility.warm();
        } else {
            self.accessibility.cool();
        }
        if region {
            self.region.warm();
        } else {
            self.region.cool();
        }
    }

    fn register_chord(&self, chord: &Shortcut, trigger: Trigger) -> Option<Box<dyn Registration>> {
        let id = hotkeys()?.register(chord, trigger)?;
        Some(Box::new(HotKey(id)))
    }

    fn probe_chord(&self, chord: &Shortcut) -> Availability {
        let Some(hotkeys) = hotkeys() else {
            return Availability::no("The system could not register this shortcut.");
        };
        match hotkeys.register(chord, Arc::new(|| {})) {
            Some(id) => {
                hotkeys.unregister(id);
                Availability::yes(None)
            }
            None => Availability::no("This shortcut is already used by the system or another app."),
        }
    }

    fn start_pair(&self, modifier: Modifier, trigger: Trigger, _: Trigger) -> BoxFuture<Result<Box<dyn Registration>, String>> {
        let hook = start_pair_hook(modifier, trigger);
        Box::pin(async move { hook.map(|hook| Box::new(hook) as Box<dyn Registration>) })
    }

    fn overlay_bounds(&self, active: &ActiveWindow) -> Rect {
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        let dpi = unsafe { GetDpiForWindow(HWND(active.id as usize as *mut _)) };
        let scale = if dpi == 0 { 1. } else { dpi as f64 / 96. };
        Rect::new(
            active.bounds.x / scale,
            active.bounds.y / scale,
            active.bounds.width / scale,
            active.bounds.height / scale,
        )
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
        self.region.close();
    }
}

/// Makes a capture overlay click-through, never activated, and topmost.
pub fn overlay_window(window: &gpui_kit::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW,
        SetWindowPos, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    let hwnd = HWND(handle.hwnd.get() as *mut _);
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let added = (WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | added);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}
