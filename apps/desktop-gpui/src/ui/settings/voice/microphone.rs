//! The saved microphone order (`MicrophoneOrderList.tsx`) and the ten-second loopback test
//! (`MicrophoneTest.tsx`), whose audio never leaves this device.

use crate::i18n::{t, t_with};
use crate::ui::settings::kit::jsx;
use crate::state::Stores;
use crate::ui::composer::voice::{Levels, waveform};
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide, tip};
use crate::voice::capture::{self, Capture, CaptureEvent, OpenError};
use crate::voice::microphones::{self, Device, Entry};
use crate::voice::state::MICROPHONE_PERMISSION_ERROR;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::{Duration, Instant};

const LOOPBACK_SECONDS: u64 = 10;

pub type OnAccess = std::rc::Rc<dyn Fn(&mut App)>;

fn format_time(seconds: f64) -> String {
    let seconds = seconds.max(0.) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn saved_order(stores: &Stores, cx: &App) -> Vec<Entry> {
    microphones::order(
        &crate::voice::client(stores, "voiceMicrophones", cx),
        crate::voice::client(stores, "voiceMicrophone", cx).as_str().unwrap_or_default(),
    )
}

/// `updateMicrophoneOrder`.
pub fn update_order(stores: &Stores, change: impl FnOnce(&[Entry]) -> Option<Vec<Entry>>, cx: &mut App) {
    let order = saved_order(stores, cx);
    if let Some(next) = change(&order) {
        crate::voice::set_client(stores, "voiceMicrophones", microphones::to_value(&next), cx);
    }
}

/// `MicrophoneOrderList`. Keyboard and pointer users reorder with the step buttons.
pub fn order_list(devices: &[Device], cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let stores = Stores::get(cx);
    let order = saved_order(&stores, cx);
    let in_use = microphones::preferred(&order, devices).key();
    let known = devices.iter().any(|d| !d.device_id.is_empty());
    let count = order.len();
    let success = crate::ui::toast::success_color();
    let success_fg = crate::theme::extra(cx).success_foreground;
    v_flex()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .children(order.iter().enumerate().map(|(index, entry)| {
            let key = entry.key();
            let name = match entry {
                Entry::Default => t("System default"),
                Entry::Device { device_id, label } => {
                    let device = devices.iter().find(|d| d.device_id == *device_id);
                    if !label.is_empty() {
                        label.clone()
                    } else {
                        device.map(|d| d.label.clone()).unwrap_or_else(|| t("Saved microphone"))
                    }
                }
            };
            let connected = match entry {
                Entry::Default => true,
                Entry::Device { device_id, .. } => devices.iter().any(|d| d.device_id == *device_id),
            };
            let status = if key == in_use {
                Some(
                    div()
                        .px_1()
                        .rounded(px(4.))
                        .bg(success.opacity(0.12))
                        .tw_2xs()
                        .text_color(success_fg)
                        .child(t("In use"))
                        .into_any_element(),
                )
            } else if matches!(entry, Entry::Device { .. }) && known && !connected {
                Some(div().tw_2xs().text_color(theme.muted_foreground).child(t("Not connected")).into_any_element())
            } else {
                None
            };
            let step = |icon: Lucide, steps: isize, enabled: bool, label: String| {
                let button = kit::ghost_icon_button(SharedString::from(format!("mic-{index}-{steps}")), icon, 24., 14., cx)
                    .tooltip(tip(label));
                if !enabled {
                    return button.opacity(0.64).into_any_element();
                }
                let (stores, key) = (stores.clone(), key.clone());
                button
                    .on_click(move |_, _, cx| update_order(&stores, |order| microphones::move_entry(order, &key, steps), cx))
                    .into_any_element()
            };
            let forget = match entry {
                Entry::Device { .. } => {
                    let (stores, key) = (stores.clone(), key.clone());
                    kit::ghost_icon_button(SharedString::from(format!("mic-{index}-forget")), Lucide::X, 24., 14., cx)
                        .tooltip(tip(t_with("Forget {name}", &[("name", &name)])))
                        .on_click(move |_, _, cx| update_order(&stores, |order| Some(microphones::forget(order, &key)), cx))
                        .into_any_element()
                }
                Entry::Default => div().size(px(24.)).flex_none().into_any_element(),
            };
            h_flex()
                .py(px(6.))
                .pl_3()
                .pr(px(6.))
                .gap_2()
                .when(index > 0, |d| d.border_t_1().border_color(theme.border.opacity(0.6)))
                .child(div().w(px(16.)).flex_none().tw_xs().text_color(theme.muted_foreground).child((index + 1).to_string()))
                .child(div().flex_none().max_w(px(420.)).tw_sm().text_color(theme.foreground).child(name.clone()))
                .child(h_flex().flex_1().min_w_0().children(status))
                .child(
                    div()
                        .size(px(24.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(lucide(Lucide::GripVertical).size(px(14.)).text_color(theme.muted_foreground.opacity(0.7))),
                )
                .child(
                    h_flex()
                        .gap_0p5()
                        .child(step(Lucide::ArrowUp, -1, index > 0, t_with("Move {name} up", &[("name", &name)])))
                        .child(step(Lucide::ArrowDown, 1, index + 1 < count, t_with("Move {name} down", &[("name", &name)])))
                        .child(forget),
                )
        }))
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TestPhase {
    Idle,
    Starting,
    Recording,
    Ready,
}

struct Recording {
    samples: Vec<f32>,
    rate: u32,
    duration: f64,
}

struct Playback {
    _sink: rodio::MixerDeviceSink,
    player: rodio::Player,
}

/// `MicrophoneTest`: records through the meter-only capture and plays back on this device.
pub struct MicrophoneTest {
    phase: TestPhase,
    error: Option<String>,
    levels: Levels,
    started_at: Option<Instant>,
    capture: Option<Capture>,
    raw: Vec<f32>,
    rate: u32,
    task: Option<Task<()>>,
    recording: Option<Recording>,
    playback: Option<Playback>,
    playing: bool,
    position: f64,
    play_failed: bool,
    tick: Option<Task<()>>,
    /// Where the playback track was laid out, so a click seeks to its position.
    track: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Lists the microphones again once access works (`onMicrophoneAccess`).
    pub on_access: Option<OnAccess>,
}

impl MicrophoneTest {
    pub fn new() -> Self {
        Self {
            phase: TestPhase::Idle,
            error: None,
            levels: Levels::default(),
            started_at: None,
            capture: None,
            raw: Vec::new(),
            rate: 48_000,
            task: None,
            recording: None,
            playback: None,
            playing: false,
            position: 0.,
            play_failed: false,
            tick: None,
            track: Default::default(),
            on_access: None,
        }
    }

    fn release(&mut self) {
        self.task = None;
        self.capture = None;
        self.tick = None;
        self.levels.reset();
    }

    fn discard(&mut self) {
        self.recording = None;
        self.playback = None;
        self.playing = false;
        self.position = 0.;
        self.play_failed = false;
        self.phase = TestPhase::Idle;
    }

    fn start(&mut self, device: String, cx: &mut Context<Self>) {
        self.release();
        self.discard();
        self.error = None;
        self.raw.clear();
        self.phase = TestPhase::Starting;
        let opening = capture::open(device, true, true);
        self.task = Some(cx.spawn(async move |this, cx| {
            let opened = opening.recv().await.unwrap_or(Err(OpenError::Other(String::new())));
            let capture = match opened {
                Ok(capture) => capture,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.release();
                        this.phase = TestPhase::Idle;
                        this.error = Some(match error {
                            OpenError::PermissionDenied => MICROPHONE_PERMISSION_ERROR.to_owned(),
                            OpenError::NotFound => "No microphone found.".to_owned(),
                            OpenError::Other(message) if !message.is_empty() => message,
                            OpenError::Other(_) => "Could not access the microphone.".to_owned(),
                        });
                        cx.notify();
                    });
                    return;
                }
            };
            let events = capture.events.clone();
            let Ok(()) = this.update(cx, |this, cx| {
                if let Some(on_access) = this.on_access.clone() {
                    cx.defer(move |cx| on_access(cx));
                }
                this.rate = capture.sample_rate;
                capture.start();
                this.capture = Some(capture);
                this.started_at = Some(Instant::now());
                this.phase = TestPhase::Recording;
                this.tick_while(cx);
                cx.notify();
            }) else {
                return;
            };
            let limit = cx.background_executor().timer(Duration::from_secs(LOOPBACK_SECONDS));
            let mut limit = Box::pin(limit);
            let mut stopping = false;
            loop {
                let next = futures_util::future::select(Box::pin(events.recv()), limit.as_mut()).await;
                let event = match next {
                    futures_util::future::Either::Left((Ok(event), _)) => event,
                    futures_util::future::Either::Left((Err(_), _)) => return,
                    futures_util::future::Either::Right(_) => {
                        if !stopping {
                            stopping = true;
                            let _ = this.update(cx, |this, _| {
                                if let Some(capture) = &this.capture {
                                    capture.stop();
                                }
                            });
                        }
                        limit = Box::pin(cx.background_executor().timer(Duration::from_secs(5)));
                        continue;
                    }
                };
                let done = this
                    .update(cx, |this, cx| this.on_event(event, cx))
                    .unwrap_or(true);
                if done {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// One capture event; true once the test ended.
    fn on_event(&mut self, event: CaptureEvent, cx: &mut Context<Self>) -> bool {
        match event {
            CaptureEvent::Level(level) => {
                self.levels.push(level);
                cx.notify();
                false
            }
            CaptureEvent::Raw(samples) => {
                self.raw.extend(samples);
                false
            }
            CaptureEvent::Stopped => {
                let duration = self.started_at.map_or(0., |at| at.elapsed().as_secs_f64().min(LOOPBACK_SECONDS as f64));
                let samples = std::mem::take(&mut self.raw);
                self.capture = None;
                self.tick = None;
                self.levels.reset();
                if samples.is_empty() {
                    self.error = Some("No audio was recorded. Try again.".into());
                    self.phase = TestPhase::Idle;
                } else {
                    self.recording = Some(Recording {
                        samples,
                        rate: self.rate,
                        duration,
                    });
                    self.phase = TestPhase::Ready;
                }
                cx.notify();
                true
            }
            CaptureEvent::Disconnected => {
                self.error = Some("The microphone disconnected.".into());
                if let Some(capture) = &self.capture {
                    capture.stop();
                }
                cx.notify();
                false
            }
            CaptureEvent::ProcessingFailed => {
                self.release();
                self.error = Some("Could not record microphone audio. Try again.".into());
                self.phase = TestPhase::Idle;
                cx.notify();
                true
            }
            CaptureEvent::Pcm(_) | CaptureEvent::Limit => false,
        }
    }

    fn stop(&mut self) {
        if let Some(capture) = &self.capture {
            capture.stop();
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.release();
        self.discard();
        self.error = None;
        cx.notify();
    }

    /// A once-a-second repaint for the elapsed time, or four a second for playback.
    fn tick_while(&mut self, cx: &mut Context<Self>) {
        let period = if self.phase == TestPhase::Ready { Duration::from_millis(250) } else { Duration::from_secs(1) };
        self.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(period).await;
                let alive = this.update(cx, |this, cx| {
                    if this.playing {
                        this.follow_playback();
                    }
                    cx.notify();
                    this.phase == TestPhase::Recording || this.playing
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        }));
    }

    fn follow_playback(&mut self) {
        let Some(playback) = &self.playback else { return };
        self.position = playback.player.get_pos().as_secs_f64();
        if playback.player.empty() {
            self.playing = false;
            self.position = self.recording.as_ref().map_or(0., |r| r.duration);
        }
    }

    fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        let Some(recording) = &self.recording else { return };
        if self.playing {
            if let Some(playback) = &self.playback {
                playback.player.pause();
            }
            self.playing = false;
            cx.notify();
            return;
        }
        self.play_failed = false;
        let ended = self.playback.as_ref().is_none_or(|p| p.player.empty());
        if ended {
            let Ok(mut sink) = rodio::DeviceSinkBuilder::open_default_sink() else {
                self.play_failed = true;
                cx.notify();
                return;
            };
            sink.log_on_drop(false);
            let player = rodio::Player::connect_new(sink.mixer());
            let (Some(channels), Some(rate)) = (std::num::NonZero::new(1), std::num::NonZero::new(recording.rate)) else {
                return;
            };
            player.append(rodio::buffer::SamplesBuffer::new(channels, rate, recording.samples.clone()));
            self.position = 0.;
            self.playback = Some(Playback { _sink: sink, player });
        } else if let Some(playback) = &self.playback {
            playback.player.play();
        }
        self.playing = true;
        self.tick_while(cx);
        cx.notify();
    }

    fn seek(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let Some(recording) = &self.recording else { return };
        let position = recording.duration * fraction.clamp(0., 1.) as f64;
        if let Some(playback) = &self.playback {
            let _ = playback.player.try_seek(Duration::from_secs_f64(position));
        }
        self.position = position;
        cx.notify();
    }

    pub fn row(this: &Entity<Self>, device: String, cx: &App) -> AnyElement {
        let test = this.read(cx);
        let theme = cx.theme().clone();
        let phase = test.phase;
        let weak = this.downgrade();
        let control = if matches!(phase, TestPhase::Recording | TestPhase::Starting) {
            let enabled = phase == TestPhase::Recording;
            let weak = weak.clone();
            kit::outline_button("microphone-test-stop", Some(Lucide::Square), t("Stop"), enabled, cx)
                .when(enabled, |b| {
                    b.on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, _| this.stop());
                    })
                })
                .into_any_element()
        } else {
            let weak = weak.clone();
            let ready = phase == TestPhase::Ready;
            kit::outline_button(
                "microphone-test-record",
                Some(if ready { Lucide::RotateCcw } else { Lucide::Mic }),
                t(if ready { "Record again" } else { "Record" }),
                true,
                cx,
            )
            .on_click(move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| this.start(device.clone(), cx));
            })
            .into_any_element()
        };
        let panel: Option<AnyElement> = if let Some(error) = &test.error {
            Some(div().flex_1().min_w_0().tw_xs().text_color(theme.danger).child(t(error)).into_any_element())
        } else {
            match phase {
                TestPhase::Starting => Some(
                    div().flex_1().min_w_0().truncate().tw_xs().text_color(theme.muted_foreground).child(jsx("Opening microphone…")).into_any_element(),
                ),
                TestPhase::Recording => {
                    let elapsed = test.started_at.map_or(0, |at| at.elapsed().as_secs().min(LOOPBACK_SECONDS));
                    Some(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(div().size(px(6.)).flex_none().rounded_full().bg(theme.danger))
                            .child(h_flex().w(px(96.)).min_w_0().child(waveform(&test.levels_snapshot(), cx)))
                            .child(
                                div()
                                    .ml_auto()
                                    .flex_none()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{} / {}", format_time(elapsed as f64), format_time(LOOPBACK_SECONDS as f64))),
                            )
                            .into_any_element(),
                    )
                }
                TestPhase::Ready => test.recording.as_ref().map(|recording| {
                    let duration = recording.duration;
                    let progress = if duration > 0. { (test.position / duration).min(1.) as f32 } else { 0. };
                    let toggle = {
                        let weak = weak.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            let _ = weak.update(cx, |this, cx| this.toggle_playback(cx));
                        }
                    };
                    let play = kit::outline_icon_button(
                        "microphone-test-play",
                        if test.playing { Lucide::Pause } else { Lucide::Play },
                        16.,
                        None,
                        cx,
                    )
                    .rounded_full()
                    .tooltip(tip(t(if test.playing { "Pause recording" } else { "Play recording" })))
                    .on_click(toggle);
                    let track = if test.play_failed {
                        div()
                            .flex_1()
                            .min_w_0()
                            .tw_xs()
                            .text_color(theme.danger)
                            .child(jsx("Could not play this recording. Try recording again."))
                            .into_any_element()
                    } else {
                        let weak = weak.clone();
                        let (laid_out, clicked) = (test.track.clone(), test.track.clone());
                        div()
                            .id("microphone-test-track")
                            .flex_1()
                            .min_w_0()
                            .h(px(10.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(4.))
                                    .rounded_full()
                                    .bg(theme.muted)
                                    .child(div().absolute().left_0().top_0().h_full().w(relative(progress)).rounded_full().bg(theme.primary))
                                    .child(
                                        div()
                                            .absolute()
                                            .top(px(-3.))
                                            .left(relative(progress))
                                            .ml(px(-5.))
                                            .size(px(10.))
                                            .rounded_full()
                                            .bg(theme.primary),
                                    ),
                            )
                            .child(
                                canvas(move |bounds, _, _| laid_out.set(Some(bounds)), |_, _, _, _| {})
                                    .absolute()
                                    .inset_0(),
                            )
                            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                                let Some(bounds) = clicked.get() else { return };
                                let fraction = (event.position.x - bounds.left()) / bounds.size.width;
                                let _ = weak.update(cx, |this, cx| this.seek(fraction, cx));
                            })
                            .into_any_element()
                    };
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .child(play)
                        .child(track)
                        .child(
                            div()
                                .flex_none()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{} / {}", format_time(test.position), format_time(duration))),
                        )
                        .into_any_element()
                }),
                TestPhase::Idle => None,
            }
        };
        let ready = phase == TestPhase::Ready && test.error.is_none();
        let close = {
            let weak = weak.clone();
            kit::ghost_icon_button("microphone-test-close", Lucide::X, 28., 16., cx)
                .tooltip(tip(t(if phase == TestPhase::Ready { "Discard recording" } else { "Cancel microphone test" })))
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| this.cancel(cx));
                })
        };
        kit::row("microphone-test", t("Test microphone"))
            .desc(t("Record ten seconds and play it back. The audio stays on this device."))
            .control(control)
            .children(panel.map(|panel| {
                h_flex()
                    .mt_3()
                    .mb_2()
                    .min_h(px(40.))
                    .gap_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border.opacity(0.6))
                    .bg(theme.muted.opacity(0.3))
                    .py_1()
                    .pr_1()
                    .map(|d| if ready { d.pl_1() } else { d.pl_3() })
                    .child(panel)
                    .child(close)
            }))
            .into_any_element()
    }

    fn levels_snapshot(&self) -> [f32; 24] {
        self.levels.snapshot()
    }
}
