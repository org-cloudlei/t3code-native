//! Browser recordings (`browser/browserRecording.ts` and `Manager.ts`'s `saveRecording`): the
//! page's captures, taken as it paints and no faster than `browserRecordingFrameRate`, encoded
//! off the UI thread by the platform encoder into what Electron's MediaRecorder writes (H.264
//! in MP4), saved under `browser-artifacts`, then a toast to reveal it or copy its path. The
//! page draws its own cursor while it records, and reports presses for the key and mouse
//! overlays (`recordingCompositor.ts`), which the encoder draws over each frame.

use crate::i18n::t;
use crate::model::toast::{Toast, ToastAction, ToastId};
use crate::state::Stores;
use crate::ui::right_panel::browser::{self as surface, BrowserEvent, TabKey};
use gpui_kit::*;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const COPIED_FOR: Duration = Duration::from_secs(2);

enum Job {
    Frame { png: std::sync::Arc<Result<Vec<u8>, String>>, time: f64 },
    Input(super::recording_input::Input, f64),
    Finish(f64, async_channel::Sender<Result<Option<Saved>, String>>),
}

struct Saved {
    path: PathBuf,
}

struct Active {
    started: Instant,
    interval: Duration,
    last_capture: Option<Instant>,
    /// The capture in flight, and whether the page painted again since it was asked for.
    pending: Option<(u64, Instant)>,
    dirty: bool,
    jobs: std::sync::mpsc::Sender<Job>,
    _throttle: Option<Task<()>>,
}

#[derive(Default)]
pub struct Recordings {
    active: HashMap<TabKey, Active>,
    /// Views that drew a recording state, redrawn when one starts or stops.
    views: HashSet<EntityId>,
    _events: Option<Subscription>,
}

struct Global_(Entity<Recordings>);

impl Global for Global_ {}

fn store(cx: &mut App) -> Entity<Recordings> {
    if let Some(global) = cx.try_global::<Global_>() {
        return global.0.clone();
    }
    let browser = surface::store(cx);
    let entity = cx.new(|cx: &mut Context<Recordings>| Recordings {
        _events: Some(cx.subscribe(&browser, |this, browser, event, cx| this.browser_event(&browser, event, cx))),
        ..Recordings::default()
    });
    cx.set_global(Global_(entity.clone()));
    entity
}

/// Whether the tab records; `window`'s view is drawn again when that changes.
pub fn active(key: &TabKey, window: &mut Window, cx: &mut App) -> bool {
    let Some(global) = cx.try_global::<Global_>() else {
        return false;
    };
    let entity = global.0.clone();
    let view = window.current_view();
    let recording = entity.read(cx).active.contains_key(key);
    if !entity.read(cx).views.contains(&view) {
        window.defer(cx, move |_, cx| {
            entity.update(cx, |this, _| {
                this.views.insert(view);
            })
        });
    }
    recording
}

/// Whether the tab records, without redrawing anything when that changes.
pub fn recording(key: &TabKey, cx: &App) -> bool {
    cx.try_global::<Global_>()
        .is_some_and(|global| global.0.read(cx).active.contains_key(key))
}

/// `handleCapture` with a recording running or Shift held: stops it, or starts one.
pub fn toggle(stores: &Stores, key: &TabKey, cx: &mut App) {
    let store = store(cx);
    let recording = store.read(cx).active.contains_key(key);
    if recording {
        store.update(cx, |this, cx| this.stop(stores, key, cx));
    } else {
        store.update(cx, |this, cx| this.start(stores, key, cx));
    }
}

/// The capture button while its tab records: `variant="secondary"`, a destructive camera and a
/// dot in its corner (still, where the web pulses it).
pub fn capture_button(button: Stateful<Div>, recording: bool, cx: &App) -> Stateful<Div> {
    use gpui_kit::component::ActiveTheme;
    use gpui_kit::prelude::FluentBuilder;
    let theme = cx.theme();
    let (secondary, danger) = (theme.secondary, theme.danger);
    button.relative().when(recording, |b| {
        b.bg(secondary).text_color(danger).child(
            div()
                .absolute()
                .top(px(2.))
                .right(px(2.))
                .size(px(6.))
                .rounded_full()
                .bg(danger),
        )
    })
}

/// `browserArtifactsDir`, as the screenshots keep it.
fn artifacts_dir() -> Option<PathBuf> {
    let home = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".t3")))?;
    Some(home.join("userdata").join("browser-artifacts"))
}

/// `recordingFileExtension`.
pub fn file_extension(mime_type: &str) -> String {
    let subtype = mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let subtype = subtype.split('/').nth(1).unwrap_or("");
    let subtype = subtype.strip_prefix("x-").unwrap_or(subtype);
    let extension: String = subtype.chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).collect();
    if extension.is_empty() { "video".into() } else { extension }
}

/// `createMediaRecorder`'s `videoBitsPerSecond`.
pub fn bits_per_second(width: u32, height: u32, frame_rate: u32) -> u32 {
    (width as f64 * height as f64 * frame_rate as f64 * 0.05).clamp(2_500_000., 50_000_000.).round() as u32
}

/// `saveRecording`'s id: base-36 milliseconds and the start of a UUID.
fn recording_id(millis: u64, uuid: &str) -> String {
    let mut digits = Vec::new();
    let mut rest = millis;
    loop {
        digits.push(std::char::from_digit((rest % 36) as u32, 36).unwrap_or('0'));
        rest /= 36;
        if rest == 0 {
            break;
        }
    }
    let base36: String = digits.iter().rev().collect();
    format!("browser-recording-{base36}-{}", &uuid[..uuid.len().min(8)])
}

/// The encoder's thread: PNG captures and page input in, the finished file out. While a
/// decoration changes on its own (a ring fading, a key's badge expiring), the last picture is
/// encoded again with it, as the web's compositor redraws its canvas.
fn encode(
    frame_rate: u32,
    mut decorations: super::recording_input::Decorations,
    started: Instant,
    jobs: std::sync::mpsc::Receiver<Job>,
) {
    let mut recorder: Option<(super::Recorder, PathBuf)> = None;
    let mut failure: Option<String> = None;
    let mut last: Option<(Vec<u8>, u32, u32)> = None;
    let push = |recorder: &mut Option<(super::Recorder, PathBuf)>,
                failure: &mut Option<String>,
                raw: &(Vec<u8>, u32, u32),
                decorations: &super::recording_input::Decorations,
                time: f64| {
        if let Some((recorder, _)) = recorder.as_mut()
            && let Err(error) = push_frame(recorder, raw, decorations, time)
        {
            *failure = Some(error);
        }
    };
    loop {
        let now = started.elapsed().as_secs_f64();
        let job = match decorations.next_redraw(now).filter(|_| last.is_some() && failure.is_none()) {
            Some(wait) => match jobs.recv_timeout(Duration::from_secs_f64(wait.clamp(0.001, 1.))) {
                Ok(job) => job,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let now = started.elapsed().as_secs_f64();
                    if let Some(raw) = &last {
                        push(&mut recorder, &mut failure, raw, &decorations, now);
                    }
                    continue;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            },
            None => match jobs.recv() {
                Ok(job) => job,
                Err(_) => return,
            },
        };
        match job {
            Job::Input(input, time) => {
                decorations.apply(&input, time);
                if let Some(raw) = last.as_ref().filter(|_| failure.is_none()) {
                    push(&mut recorder, &mut failure, raw, &decorations, time);
                }
            }
            Job::Frame { png, time } => {
                if failure.is_some() {
                    continue;
                }
                let Ok(png) = png.as_ref() else { continue };
                let Some((pixels, width, height)) = bgra(png) else { continue };
                if recorder.is_none() {
                    match open(width, height, frame_rate) {
                        Ok(opened) => recorder = Some(opened),
                        Err(error) => {
                            failure = Some(error);
                            continue;
                        }
                    }
                }
                let raw = (pixels, width, height);
                push(&mut recorder, &mut failure, &raw, &decorations, time);
                last = Some(raw);
            }
            Job::Finish(time, reply) => {
                let result = match (failure.take(), recorder.take()) {
                    (Some(error), _) => Err(error),
                    // Nothing was captured, so nothing is saved.
                    (None, None) => Ok(None),
                    (None, Some((mut recorder, part))) => {
                        // The last picture holds until the moment the recording stopped.
                        if let Some(raw) = &last {
                            let _ = push_frame(&mut recorder, raw, &decorations, time);
                        }
                        let extension = file_extension(recorder.mime_type);
                        recorder.encoder.finish().and_then(|()| {
                            let path = part.with_extension(extension);
                            std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
                            Ok(Some(Saved { path }))
                        })
                    }
                };
                let _ = reply.send_blocking(result);
                return;
            }
        }
    }
}

/// One picture, with whatever decorations show at `time`.
fn push_frame(
    recorder: &mut super::Recorder,
    (pixels, width, height): &(Vec<u8>, u32, u32),
    decorations: &super::recording_input::Decorations,
    time: f64,
) -> Result<(), String> {
    if !decorations.visible(time) {
        return recorder.encoder.push(pixels, *width, *height, time);
    }
    let mut decorated = pixels.clone();
    decorations.draw(&mut decorated, *width, *height, time);
    recorder.encoder.push(&decorated, *width, *height, time)
}

fn bgra(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let decoded = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
    let (width, height) = (decoded.width(), decoded.height());
    let mut pixels = decoded.into_rgba8().into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some((pixels, width, height))
}

fn open(width: u32, height: u32, frame_rate: u32) -> Result<(super::Recorder, PathBuf), String> {
    let dir = artifacts_dir().ok_or("No home directory.")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let millis = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let id = recording_id(millis, &uuid::Uuid::new_v4().to_string());
    let part = dir.join(format!("{id}.part"));
    let recorder = super::encoder(&part, width, height, frame_rate, bits_per_second(width, height, frame_rate))?;
    Ok((recorder, part))
}

impl Recordings {
    fn repaint(&mut self, cx: &mut Context<Self>) {
        for view in std::mem::take(&mut self.views) {
            App::notify(cx, view);
        }
        cx.notify();
    }

    fn start(&mut self, stores: &Stores, key: &TabKey, cx: &mut Context<Self>) {
        let frame_rate = crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "browserRecordingFrameRate")
            .as_u64()
            .filter(|rate| *rate > 0)
            .unwrap_or(30) as u32;
        let prefs = &stores.prefs.read(cx).prefs;
        let flag = |key: &str| crate::ui::settings::client_value(prefs, key).as_bool() == Some(true);
        let options = super::recording_input::Options {
            show_key_presses: flag("browserRecordingShowKeyPresses"),
            show_mouse_presses: flag("browserRecordingShowMousePresses"),
        };
        let primary = {
            use gpui_kit::component::ActiveTheme;
            let rgb = cx.theme().primary.to_rgb();
            [rgb.r, rgb.g, rgb.b].map(|c| (c.clamp(0., 1.) * 255.).round() as u8)
        };
        let decorations = super::recording_input::Decorations::new(options, primary, frame_rate);
        let started = Instant::now();
        let (jobs, inbox) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("browser-recording".into())
            .spawn(move || encode(frame_rate, decorations, started, inbox));
        if let Err(error) = spawned {
            stores.show_toast(
                Toast::error(t("Unable to start recording")).error_description(error.to_string()),
                cx,
            );
            return;
        }
        self.active.insert(
            key.clone(),
            Active {
                started,
                interval: Duration::from_secs_f64(1. / frame_rate as f64),
                last_capture: None,
                pending: None,
                dirty: true,
                jobs,
                _throttle: None,
            },
        );
        let browser = surface::store(cx);
        browser.update(cx, |browser, _| {
            browser.watch_frames(key, true);
            browser.record_input(key, Some((options.show_key_presses, options.show_mouse_presses)));
        });
        self.capture(key, cx);
        self.repaint(cx);
    }

    /// Asks for the page's picture, at most once per frame interval and one at a time.
    fn capture(&mut self, key: &TabKey, cx: &mut Context<Self>) {
        let browser = surface::store(cx);
        let Some(active) = self.active.get_mut(key) else { return };
        if active.pending.is_some() {
            active.dirty = true;
            return;
        }
        let now = Instant::now();
        if let Some(last) = active.last_capture
            && now.duration_since(last) < active.interval
        {
            active.dirty = true;
            if active._throttle.is_none() {
                let wait = active.interval - now.duration_since(last);
                let key = key.clone();
                active._throttle = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(active) = this.active.get_mut(&key) {
                            active._throttle = None;
                            if active.dirty {
                                this.capture(&key, cx);
                            }
                        }
                    });
                }));
            }
            return;
        }
        let Some(id) = browser.update(cx, |browser, _| browser.capture(key)) else {
            return;
        };
        active.dirty = false;
        active.last_capture = Some(now);
        active.pending = Some((id, now));
    }

    fn browser_event(&mut self, _: &Entity<surface::BrowserStore>, event: &BrowserEvent, cx: &mut Context<Self>) {
        match event {
            BrowserEvent::Painted(key) if self.active.contains_key(key) => self.capture(key, cx),
            BrowserEvent::RecordingInput(key, input) => {
                let Some(active) = self.active.get(key) else { return };
                if let Some(input) = super::recording_input::Input::parse(input) {
                    let _ = active.jobs.send(Job::Input(input, active.started.elapsed().as_secs_f64()));
                }
            }
            BrowserEvent::Captured(key, id, png) => {
                let Some(active) = self.active.get_mut(key) else { return };
                let Some((_, asked)) = active.pending.filter(|(pending, _)| pending == id) else {
                    return;
                };
                active.pending = None;
                let time = asked.duration_since(active.started).as_secs_f64();
                let _ = active.jobs.send(Job::Frame { png: png.clone(), time });
                if active.dirty {
                    self.capture(key, cx);
                }
            }
            _ => {}
        }
    }

    /// `stopBrowserRecording`, then `Recording saved` or why it couldn't be.
    fn stop(&mut self, stores: &Stores, key: &TabKey, cx: &mut Context<Self>) {
        let Some(active) = self.active.remove(key) else { return };
        let browser = surface::store(cx);
        browser.update(cx, |browser, _| {
            browser.watch_frames(key, false);
            browser.record_input(key, None);
        });
        let (reply, saved) = async_channel::bounded(1);
        let time = active.started.elapsed().as_secs_f64();
        let _ = active.jobs.send(Job::Finish(time, reply));
        self.repaint(cx);
        let stores = stores.clone();
        let thread_id = key.0.clone();
        cx.spawn(async move |_, cx| {
            let result = saved.recv().await.unwrap_or_else(|_| Err("The recording stopped unexpectedly.".into()));
            cx.update(|cx| match result {
                Ok(None) => {}
                Ok(Some(saved)) => {
                    let toast = Rc::new(RecordingToast {
                        stores: stores.clone(),
                        thread_id,
                        path: saved.path,
                        id: Cell::new(0),
                        copied: Cell::new(false),
                    });
                    let id = stores.show_toast(toast.toast(), cx);
                    toast.id.set(id);
                }
                Err(error) => {
                    stores.show_toast(Toast::error(t("Unable to stop recording")).error_description(error), cx);
                }
            });
        })
        .detach();
    }
}

struct RecordingToast {
    stores: Stores,
    thread_id: String,
    path: PathBuf,
    id: Cell<ToastId>,
    copied: Cell<bool>,
}

/// `revealInFileExplorerLabel`.
fn reveal_label() -> String {
    t(if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else if cfg!(target_os = "windows") {
        "Reveal in File Explorer"
    } else {
        "Reveal in Files"
    })
}

impl RecordingToast {
    /// `updateRecordingToast`.
    fn toast(self: &Rc<Self>) -> Toast {
        let copy: ToastAction = {
            let this = self.clone();
            Rc::new(move |_, _, cx| this.copy_path(cx))
        };
        let reveal = self.path.clone();
        Toast::success(t("Recording saved"))
            .stacked()
            .thread(self.thread_id.clone())
            .extra_action(
                t(if self.copied.get() { "Copied!" } else { "Copy path" }),
                (!self.copied.get()).then_some(copy),
            )
            .action(reveal_label(), move |_, _, cx| cx.reveal_path(&reveal))
    }

    fn refresh(self: &Rc<Self>, cx: &mut App) {
        let toast = self.toast();
        let id = self.id.get();
        self.stores.toasts.update(cx, |store, cx| store.update(id, toast, cx));
    }

    fn copy_path(self: &Rc<Self>, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.path.display().to_string()));
        self.copied.set(true);
        self.refresh(cx);
        let this = self.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            cx.update(|cx| {
                this.copied.set(false);
                this.refresh(cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{bits_per_second, file_extension, recording_id};

    #[test]
    fn recordings_are_named_as_electron_names_them() {
        assert_eq!(file_extension("video/mp4;codecs=avc1"), "mp4");
        assert_eq!(file_extension("video/webm;codecs=vp8"), "webm");
        assert_eq!(file_extension("video/x-matroska"), "matroska");
        assert_eq!(file_extension(""), "video");
        assert_eq!(recording_id(1_700_000_000_000, "abcdef12-3456"), "browser-recording-loyw3v28-abcdef12");
    }

    #[test]
    fn bitrates_follow_the_frame_size_and_rate() {
        assert_eq!(bits_per_second(1920, 1080, 30), 3_110_400);
        assert_eq!(bits_per_second(320, 240, 30), 2_500_000);
        assert_eq!(bits_per_second(7680, 4320, 60), 50_000_000);
    }
}
