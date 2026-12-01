//! A file tab's audio (`WorkspaceAudioPreview` → `AudioPreview`'s `<audio controls>`): the file
//! plays in place through rodio, with Chromium's control bar: play, the time, a seek track and
//! mute. The output device opens only while the sound plays, and the bar repaints only then.

use super::{Retry, Target, failure, fetch, loading};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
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

/// `playbackRate`'s choices in Chromium's overflow menu.
pub const RATES: [f32; 8] = [0.25, 0.5, 0.75, 1., 1.25, 1.5, 1.75, 2.];

pub enum Report {
    Ended,
    Failed,
}

/// The playback thread: the device and player live there, made on play and dropped on pause.
fn serve(
    bytes: Shared,
    rate: super::stretch::Rate,
    commands: std::sync::mpsc::Receiver<Command>,
    reports: async_channel::Sender<Report>,
) {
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
                    let mut decoder = rodio::Decoder::new(Cursor::new(bytes.clone())).ok()?;
                    use rodio::Source;
                    let _ = decoder.try_seek(from);
                    player.append(super::stretch::Stretch::new(decoder, rate.clone()));
                    let ended = reports.clone();
                    player.append(rodio::source::EmptyCallback::new(Box::new(move || {
                        let _ = ended.try_send(Report::Ended);
                    })));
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
    /// The volume slider's level, apart from mute.
    pub volume: f32,
    rate: super::stretch::Rate,
}

impl Player {
    /// Reads the sound's length and starts its thread; run it off the UI thread. Reports arrive
    /// on the receiver.
    pub fn open(bytes: Vec<u8>) -> Result<(Self, async_channel::Receiver<Report>), String> {
        Self::open_shared(Arc::new(bytes))
    }

    /// `open` over bytes another view keeps, such as a book's.
    pub fn open_shared(bytes: Arc<Vec<u8>>) -> Result<(Self, async_channel::Receiver<Report>), String> {
        let bytes = Shared(bytes);
        let total = duration(&bytes)?;
        let (commands, inbox) = std::sync::mpsc::channel();
        let (reports, events) = async_channel::unbounded();
        let rate = super::stretch::Rate::default();
        let shared = rate.clone();
        std::thread::Builder::new()
            .name("audio-preview".into())
            .spawn(move || serve(bytes, shared, inbox, reports))
            .map_err(|error| error.to_string())?;
        Ok((
            Self {
                total,
                commands,
                position: Duration::ZERO,
                started: None,
                muted: false,
                volume: 1.,
                rate,
            },
            events,
        ))
    }

    pub fn playing(&self) -> bool {
        self.started.is_some()
    }

    pub fn elapsed(&self) -> Duration {
        let played = self.started.map_or(Duration::ZERO, |at| at.elapsed().mul_f32(self.rate.get()));
        let position = self.position + played;
        self.total.map_or(position, |total| position.min(total))
    }

    fn level(&self) -> f32 {
        if self.muted { 0. } else { self.volume }
    }

    pub fn rate(&self) -> f32 {
        self.rate.get()
    }

    /// `playbackRate`: playback goes on from where it stands at the new rate.
    pub fn set_rate(&mut self, rate: f32) {
        if self.playing() {
            self.position = self.elapsed();
            self.started = Some(Instant::now());
        }
        self.rate.set(rate);
    }

    /// The volume slider: any level above zero also unmutes, as Chromium's slider does.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0., 1.);
        self.muted = self.volume == 0.;
        let _ = self.commands.send(Command::Volume(self.level()));
    }

    pub fn play_from(&mut self, from: Duration) {
        self.position = from;
        self.started = Some(Instant::now());
        let _ = self.commands.send(Command::Play {
            from,
            volume: self.level(),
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
        if !muted && self.volume == 0. {
            self.volume = 1.;
        }
        let _ = self.commands.send(Command::Volume(self.level()));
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

/// Chromium's overflow menu: its first page, or the playback speeds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Main,
    Speed,
}

/// Where a control bar's sound comes from: a file, or bytes a book holds.
enum Origin {
    File(Target),
    Bytes(String, Arc<Vec<u8>>),
}

pub struct AudioPreview {
    origin: Origin,
    state: State,
    track: Rc<Cell<Bounds<Pixels>>>,
    volume_track: Rc<Cell<Bounds<Pixels>>>,
    /// The volume slider shows while the pointer is over the mute button or the slider.
    volume_open: bool,
    menu: Option<Menu>,
    _load: Option<Task<()>>,
    ticker: Option<Task<()>>,
}

impl AudioPreview {
    pub fn new(target: Target, cx: &mut Context<Self>) -> Self {
        let mut this = Self::with_origin(Origin::File(target));
        this.load(cx);
        this
    }

    fn with_origin(origin: Origin) -> Self {
        Self {
            origin,
            state: State::Loading,
            track: Rc::default(),
            volume_track: Rc::default(),
            volume_open: false,
            menu: None,
            _load: None,
            ticker: None,
        }
    }

    /// An `<audio controls>` in a book's page: Chromium's 300px bar over the book's bytes.
    pub fn embedded(name: String, bytes: Arc<Vec<u8>>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::with_origin(Origin::Bytes(name, bytes.clone()));
        this._load = Some(cx.spawn(async move |this, cx| {
            let opened = cx.background_executor().spawn(async move { Player::open_shared(bytes) }).await;
            let _ = this.update(cx, |this, cx| this.ready(opened, cx));
        }));
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.state = State::Loading;
        let target = match &self.origin {
            Origin::File(target) => target.clone(),
            Origin::Bytes(..) => return,
        };
        let reply = fetch::bytes(target.resource(false, false), MAX_AUDIO, cx);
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
            let _ = this.update(cx, |this, cx| this.ready(opened, cx));
        }));
    }

    /// The opened sound, and its reports until the view goes.
    fn ready(&mut self, opened: Result<(Player, async_channel::Receiver<Report>), String>, cx: &mut Context<Self>) {
        let Ok((player, events)) = opened else {
            self.state = State::Failed;
            cx.notify();
            return;
        };
        self.state = State::Ready(player);
        cx.notify();
        self._load = Some(cx.spawn(async move |this, cx| {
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

    fn set_volume(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bounds = self.volume_track.get();
        let width = f32::from(bounds.size.width).max(1.);
        if let Some(player) = self.player() {
            player.set_volume(f32::from(x - bounds.origin.x) / width);
            cx.notify();
        }
    }

    fn set_rate(&mut self, rate: f32, cx: &mut Context<Self>) {
        if let Some(player) = self.player() {
            player.set_rate(rate);
        }
        self.menu = None;
        cx.notify();
    }

    /// The overflow menu, over the bar's right end as Chromium places it.
    fn render_menu(&self, menu: Menu, rate: f32, pill: Hsla, ink: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let hover = ink.opacity(0.08);
        let row = |id: SharedString, icon: Option<Lucide>, label: SharedString| {
            div()
                .id(id)
                .h(px(48.))
                .px(px(16.))
                .flex()
                .items_center()
                .gap(px(16.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(
                    div()
                        .size(px(24.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(icon.map(|icon| lucide(icon).size(px(20.)).text_color(ink.opacity(0.6)))),
                )
                .child(div().tw(14., 20.).text_color(ink.opacity(0.87)).child(label))
        };
        let items: Vec<AnyElement> = match menu {
            Menu::Main => vec![
                row("audio-download".into(), Some(Lucide::Download), "Download".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        match &this.origin {
                            Origin::File(target) => super::download(target, cx),
                            Origin::Bytes(name, bytes) => super::save_as(name.clone(), Rc::new(bytes.to_vec()), cx),
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
                row("audio-speed".into(), Some(Lucide::Gauge), "Playback speed".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu = Some(Menu::Speed);
                        cx.notify();
                    }))
                    .into_any_element(),
            ],
            Menu::Speed => std::iter::once(
                row("audio-speed-back".into(), Some(Lucide::ArrowLeft), "Playback speed".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu = Some(Menu::Main);
                        cx.notify();
                    }))
                    .into_any_element(),
            )
            .chain(RATES.iter().enumerate().map(|(index, value)| {
                let value = *value;
                let label: SharedString = if value == 1. { "Normal".into() } else { format_rate(value).into() };
                row(SharedString::from(format!("audio-rate-{index}")), (rate == value).then_some(Lucide::Check), label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_rate(value, cx)))
                    .into_any_element()
            }))
            .collect(),
        };
        div()
            .id("audio-menu")
            .debug_selector(|| "Media controls menu".into())
            .absolute()
            .right(px(1.))
            .bottom(px(1.))
            .min_w(px(180.))
            .max_h(px(250.))
            .overflow_y_scroll()
            .py(px(5.))
            .rounded(px(2.))
            .bg(pill.blend(white().opacity(if ink == white() { 0. } else { 1. })))
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.4),
                offset: point(px(0.), px(1.)),
                blur_radius: px(9.),
                spread_radius: px(0.),
                inset: false,
            }])
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(items)
            .into_any_element()
    }
}

/// A rate as Chromium's menu lists it: `0.25`, `1.5`, `2`.
fn format_rate(rate: f32) -> String {
    let text = format!("{rate:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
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
        let level = if muted { 0. } else { player.volume };
        let rate = player.rate();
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
        let name: SharedString = match &self.origin {
            Origin::File(target) => target.name().into(),
            Origin::Bytes(name, _) => name.clone().into(),
        };
        let embedded = matches!(self.origin, Origin::Bytes(..));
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
                h_flex()
                    .id("audio-volume")
                    .flex_none()
                    .h(px(32.))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if this.volume_open != *hovered {
                            this.volume_open = *hovered;
                            cx.notify();
                        }
                    }))
                    .when(self.volume_open, |d| {
                        let volume_track = self.volume_track.clone();
                        d.child(
                            div()
                                .id("audio-volume-slider")
                                .debug_selector(|| "Volume".into())
                                .relative()
                                .w(px(56.))
                                .h(px(32.))
                                .mx(px(6.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .child(
                                    canvas(move |bounds, _, _| volume_track.set(bounds), |_, _, _, _| {})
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
                                                .w(relative(level))
                                                .rounded_full()
                                                .bg(ink.opacity(0.87)),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .top(px(-4.))
                                                .left(relative(level))
                                                .ml(px(-6.))
                                                .size(px(12.))
                                                .rounded_full()
                                                .bg(ink.opacity(0.87)),
                                        ),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, _, cx| this.set_volume(event.position.x, cx)),
                                )
                                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                    if event.pressed_button == Some(MouseButton::Left) {
                                        this.set_volume(event.position.x, cx);
                                    }
                                })),
                        )
                    })
                    .child(
                        button(
                            "audio-mute",
                            if muted || level == 0. { Lucide::VolumeX } else { Lucide::Volume2 },
                            if muted { "Unmute" } else { "Mute" },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(player) = this.player() {
                                player.set_muted(!player.muted);
                                cx.notify();
                            }
                        })),
                    ),
            )
            .child(
                button("audio-more", Lucide::EllipsisVertical, "Show more media controls").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.menu = match this.menu {
                            Some(_) => None,
                            None => Some(Menu::Main),
                        };
                        cx.notify();
                    },
                )),
            );
        let menu = self.menu.map(|menu| self.render_menu(menu, rate, pill, ink, cx));
        if embedded {
            return div().relative().w(px(300.)).max_w_full().child(bar).children(menu).into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(div().relative().w_full().max_w(px(576.)).child(bar).children(menu))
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
        assert_eq!(super::format_rate(0.25), "0.25");
        assert_eq!(super::format_rate(1.5), "1.5");
        assert_eq!(super::format_rate(2.), "2");
        assert_eq!(audio_time(0.), "0:00");
        assert_eq!(audio_time(65.9), "1:05");
        assert_eq!(audio_time(600.), "10:00");
        let length = duration(&Shared(wav(12_000).into())).unwrap().unwrap();
        assert_eq!(length.as_millis(), 1500);
        assert!(duration(&Shared(b"not audio".to_vec().into())).is_err());
    }
}
