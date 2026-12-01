//! A file tab's audio (`WorkspaceAudioPreview` → `AudioPreview`'s `<audio controls>`): the file
//! plays in place through rodio, with Chromium's control bar: play, the time, a seek track and
//! mute. The output device opens only while the sound plays, and the bar repaints only then.

use super::{Retry, Target, failure, fetch, loading};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use std::cell::Cell;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Audio files read in full before they play.
const MAX_AUDIO: u64 = 256 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(250);

/// `audioTime`: minutes and two-digit seconds.
pub fn audio_time(seconds: f64) -> String {
    let seconds = seconds.max(0.);
    format!("{}:{:02}", (seconds / 60.).floor() as u64, (seconds % 60.).floor() as u64)
}

/// The file's bytes, shared by every play without copying them.
#[derive(Clone)]
pub(crate) struct Shared(pub(crate) Arc<Vec<u8>>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// How long the sound runs, when its container says.
pub(crate) fn duration(bytes: &Shared) -> Result<Option<Duration>, String> {
    use rodio::Source;
    let decoder = rodio::Decoder::new(Cursor::new(bytes.clone())).map_err(|e| e.to_string())?;
    Ok(decoder.total_duration())
}

enum Command {
    Play { from: Duration, volume: f32 },
    Pause,
    Volume(f32),
}

pub enum Report {
    Ended,
    Failed,
}

/// The playback thread: the device and player live there, made on play and dropped on pause.
fn serve(bytes: Shared, commands: std::sync::mpsc::Receiver<Command>, reports: async_channel::Sender<Report>) {
    let mut playing: Option<(rodio::MixerDeviceSink, rodio::Player)> = None;
    while let Ok(command) = commands.recv() {
        match command {
            Command::Play { from, volume } => {
                // The old device closes before the next one opens.
                drop(playing.take());
                let started = (|| {
                    let mut sink = rodio::DeviceSinkBuilder::open_default_sink().ok()?;
                    sink.log_on_drop(false);
                    let player = rodio::Player::connect_new(sink.mixer());
                    let decoder = rodio::Decoder::new(Cursor::new(bytes.clone())).ok()?;
                    player.append(decoder);
                    let ended = reports.clone();
                    player.append(rodio::source::EmptyCallback::new(Box::new(move || {
                        let _ = ended.try_send(Report::Ended);
                    })));
                    let _ = player.try_seek(from);
                    player.set_volume(volume);
                    player.play();
                    Some((sink, player))
                })();
                if started.is_none() {
                    let _ = reports.try_send(Report::Failed);
                }
                playing = started;
            }
            Command::Pause => playing = None,
            Command::Volume(volume) => {
                if let Some((_, player)) = &playing {
                    player.set_volume(volume);
                }
            }
        }
    }
}

/// One sound ready to play: its length, where playback stands, and its thread. The device opens
/// on play and closes on pause, so a paused sound costs nothing.
pub struct Player {
    pub total: Option<Duration>,
    commands: std::sync::mpsc::Sender<Command>,
    /// Where playback stands while paused, or started from while playing.
    position: Duration,
    started: Option<Instant>,
    pub muted: bool,
}

impl Player {
    /// Reads the sound's length and starts its thread; run it off the UI thread. Reports arrive
    /// on the receiver.
    pub fn open(bytes: Vec<u8>) -> Result<(Self, async_channel::Receiver<Report>), String> {
        let bytes = Shared(Arc::new(bytes));
        let total = duration(&bytes)?;
        let (commands, inbox) = std::sync::mpsc::channel();
        let (reports, events) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("audio-preview".into())
            .spawn(move || serve(bytes, inbox, reports))
            .map_err(|error| error.to_string())?;
        Ok((
            Self {
                total,
                commands,
                position: Duration::ZERO,
                started: None,
                muted: false,
            },
            events,
        ))
    }

    pub fn playing(&self) -> bool {
        self.started.is_some()
    }

    pub fn elapsed(&self) -> Duration {
        let position = self.position + self.started.map_or(Duration::ZERO, |at| at.elapsed());
        self.total.map_or(position, |total| position.min(total))
    }

    fn volume(&self) -> f32 {
        if self.muted { 0. } else { 1. }
    }

    pub fn play_from(&mut self, from: Duration) {
        self.position = from;
        self.started = Some(Instant::now());
        let _ = self.commands.send(Command::Play {
            from,
            volume: self.volume(),
        });
    }

    pub fn pause(&mut self) {
        self.position = self.elapsed();
        self.started = None;
        let _ = self.commands.send(Command::Pause);
    }

    /// Playing toggles to paused, paused to playing from where it stood.
    pub fn toggle(&mut self) {
        if self.playing() {
            self.pause();
        } else {
            self.play_from(self.position);
        }
    }

    pub fn seek(&mut self, fraction: f32) {
        let Some(total) = self.total else { return };
        let to = total.mul_f32(fraction.clamp(0., 1.));
        if self.playing() {
            self.play_from(to);
        } else {
            self.position = to;
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        let _ = self.commands.send(Command::Volume(self.volume()));
    }

    /// The end of the sound: back to the start, paused.
    pub fn ended(&mut self) {
        self.started = None;
        self.position = Duration::ZERO;
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Pause);
    }
}

/// A repaint every quarter second while `view` plays (`timeupdate`).
pub fn ticker<V: 'static>(cx: &mut Context<V>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
}

enum State {
    Loading,
    Failed,
    Ready(Player),
}

pub struct AudioPreview {
    target: Target,
    state: State,
    track: Rc<Cell<Bounds<Pixels>>>,
    _load: Option<Task<()>>,
    ticker: Option<Task<()>>,
}

impl AudioPreview {
    pub fn new(target: Target, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            target,
            state: State::Loading,
            track: Rc::default(),
            _load: None,
            ticker: None,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.state = State::Loading;
        let reply = fetch::bytes(self.target.resource(false, false), MAX_AUDIO, cx);
        self._load = Some(cx.spawn(async move |this, cx| {
            let Ok(bytes) = reply.recv().await else { return };
            this.update(cx, |this, cx| this.open(bytes, cx)).ok();
        }));
        cx.notify();
    }

    fn open(&mut self, bytes: Result<Vec<u8>, String>, cx: &mut Context<Self>) {
        let Ok(bytes) = bytes else {
            self.state = State::Failed;
            cx.notify();
            return;
        };
        self._load = Some(cx.spawn(async move |this, cx| {
            let opened = cx.background_executor().spawn(async move { Player::open(bytes) }).await;
            let Ok((player, events)) = opened else {
                let _ = this.update(cx, |this, cx| {
                    this.state = State::Failed;
                    cx.notify();
                });
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.state = State::Ready(player);
                cx.notify();
            });
            while let Ok(report) = events.recv().await {
                let alive = this
                    .update(cx, |this, cx| {
                        match report {
                            Report::Ended => {
                                if let State::Ready(player) = &mut this.state {
                                    player.ended();
                                }
                            }
                            Report::Failed => this.state = State::Failed,
                        }
                        this.ticker = None;
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        }));
    }

    fn player(&mut self) -> Option<&mut Player> {
        match &mut self.state {
            State::Ready(player) => Some(player),
            _ => None,
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        let Some(player) = self.player() else { return };
        player.toggle();
        let playing = player.playing();
        self.ticker = playing.then(|| ticker(cx));
        cx.notify();
    }

    fn seek(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let Some(player) = self.player() {
            player.seek(fraction);
            cx.notify();
        }
    }
}

impl Render for AudioPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let player = match &self.state {
            State::Loading => return loading(cx),
            State::Failed => {
                let view = cx.entity().downgrade();
                let retry: Retry = Rc::new(move |cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.load(cx));
                });
                return failure("Unable to load audio.", Some(retry), cx);
            }
            State::Ready(player) => player,
        };
        let total = player.total;
        let playing = player.playing();
        let muted = player.muted;
        let elapsed = player.elapsed();
        let fraction = total.map_or(0., |total| {
            (elapsed.as_secs_f32() / total.as_secs_f32().max(0.001)).clamp(0., 1.)
        });
        let time = match total {
            Some(total) => format!(
                "{} / {}",
                audio_time(elapsed.as_secs_f64()),
                audio_time(total.as_secs_f64())
            ),
            None => audio_time(elapsed.as_secs_f64()),
        };
        // Chromium's media controls: a 54px pill in the page's color scheme.
        let (pill, ink): (Hsla, Hsla) = if theme.is_dark() {
            (rgb(0x3b3b3b).into(), white())
        } else {
            (rgb(0xf1f3f4).into(), black())
        };
        let rail = ink.opacity(0.2);
        let hover = ink.opacity(0.08);
        let name: SharedString = self.target.name().into();
        let button = |id: &'static str, icon: Lucide, label: &'static str| {
            div()
                .id(id)
                .size(px(32.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .tooltip(tip(label))
                .child(lucide(icon).size(px(18.)).text_color(ink.opacity(0.87)))
        };
        let track = self.track.clone();
        let seek_bounds = self.track.clone();
        let bar = h_flex()
            .id("audio-controls")
            .debug_selector(move || name.to_string())
            .w_full()
            .max_w(px(576.))
            .h(px(54.))
            .px(px(11.))
            .gap(px(6.))
            .rounded_full()
            .bg(pill)
            .text_color(ink.opacity(0.87))
            .child(
                button(
                    "audio-play",
                    if playing { Lucide::Pause } else { Lucide::Play },
                    if playing { "Pause" } else { "Play" },
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            )
            .child(div().flex_none().tw(13., 16.).child(time))
            .child(
                div()
                    .id("audio-seek")
                    .relative()
                    .flex_1()
                    .min_w(px(40.))
                    .h(px(32.))
                    .mx(px(8.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        canvas(move |bounds, _, _| track.set(bounds), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(rail)
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .h_full()
                                    .w(relative(fraction))
                                    .rounded_full()
                                    .bg(ink.opacity(0.87)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-4.))
                                    .left(relative(fraction))
                                    .ml(px(-6.))
                                    .size(px(12.))
                                    .rounded_full()
                                    .bg(ink.opacity(0.87)),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let bounds = seek_bounds.get();
                            let width = f32::from(bounds.size.width).max(1.);
                            this.seek(f32::from(event.position.x - bounds.origin.x) / width, cx);
                        }),
                    ),
            )
            .child(
                button(
                    "audio-mute",
                    if muted { Lucide::VolumeX } else { Lucide::Volume2 },
                    if muted { "Unmute" } else { "Mute" },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(player) = this.player() {
                        player.set_muted(!player.muted);
                        cx.notify();
                    }
                })),
            );
        div()
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(bar)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Shared, audio_time, duration};

    /// A mono 8 kHz WAV of `samples` silent samples.
    pub(crate) fn wav(samples: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(b"RIFF");
        out.extend((36 + samples * 2).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(8000u32.to_le_bytes());
        out.extend(16000u32.to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend((samples * 2).to_le_bytes());
        out.resize(out.len() + samples as usize * 2, 0);
        out
    }

    #[test]
    fn times_and_durations_read_like_the_web() {
        assert_eq!(audio_time(0.), "0:00");
        assert_eq!(audio_time(65.9), "1:05");
        assert_eq!(audio_time(600.), "10:00");
        let length = duration(&Shared(wav(12_000).into())).unwrap().unwrap();
        assert_eq!(length.as_millis(), 1500);
        assert!(duration(&Shared(b"not audio".to_vec().into())).is_err());
    }
}
