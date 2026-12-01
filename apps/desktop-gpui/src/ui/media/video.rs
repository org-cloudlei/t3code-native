//! `media/MediaVideoPlayer.tsx`: a video that plays in place, with Chromium's `<video controls>`
//! (play, the time, a seek track, volume and fullscreen) drawn over its frames, labelled in
//! Chromium's own English as the audio preview's bar is. Frames come
//! from `crate::media` and repaint only this view, only while it plays or seeks.
//!
//! A player lives as long as the element that shows it ([`player`] keys it by the caller's
//! id), so a video scrolled out of the timeline stops and releases its decoder.

use super::store::{self, Source};
use super::viewer::{open_media_link, secondary_button};
use super::{Item, Kind};
use crate::i18n::{t, t_with};
use crate::media::{self, Frame, Image, Playback, Sink};
use crate::ui::right_panel::preview::audio::audio_time;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// How a player sizes itself in the box its caller gives it.
#[derive(Clone, Copy, PartialEq)]
pub enum Layout {
    /// `aspect-video w-full`, the frame letterboxed (chat markdown).
    Inline,
    /// At its own size inside `max` (`aspect-auto w-auto max-w-[…] max-h-[…]`, the viewer).
    Within(Size<Pixels>),
    /// At its own size inside the parent's box (a file tab).
    Fill,
    /// The first frame filling its box, without controls (a sent message's video cell).
    Thumbnail,
}

#[derive(Clone)]
pub struct Options {
    pub layout: Layout,
    pub autoplay: bool,
    /// The page the video came from, for "Open original".
    pub original_url: Option<String>,
    /// `stateClassName`'s viewer card in place of the inline ones.
    pub expanded_states: bool,
    /// The video box's rounded border, as the border color's opacity.
    pub border: Option<f32>,
    /// `actionsSource`: the copy and save menu, and what hovering the player names.
    pub actions: Option<super::video_menu::Actions>,
}

impl Options {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            autoplay: false,
            original_url: None,
            expanded_states: false,
            border: None,
            actions: None,
        }
    }
}

enum State {
    Resolving,
    Failed(Option<String>),
    Ready(Box<dyn Playback>),
}

pub struct VideoPlayer {
    source: Source,
    label: SharedString,
    options: Options,
    state: State,
    sink: Option<Arc<Sink>>,
    frame: Option<Frame>,
    natural: Option<(u32, u32)>,
    duration: Option<f64>,
    position: f64,
    playing: bool,
    ended: bool,
    muted: bool,
    volume: f64,
    hovered: bool,
    fullscreen: bool,
    retrying: bool,
    /// Where the timeline, the volume track and the frame box were last drawn.
    timeline: Rc<Cell<Bounds<Pixels>>>,
    volume_track: Rc<Cell<Bounds<Pixels>>>,
    frame_box: Rc<Cell<Bounds<Pixels>>>,
    scrubbing: Option<Scrub>,
    focus: FocusHandle,
    /// The loaded file's revision, when the server reports one.
    revision: Option<String>,
    /// The file changed while it played; it loads again once playback pauses.
    reload_on_pause: bool,
    /// Where the player is drawn, for a keyboard-opened menu.
    shown_at: Rc<Cell<Bounds<Pixels>>>,
    /// The menu opened since the pointer last came or went; the tooltip stays away until then.
    menu_open: bool,
    _tasks: Vec<Task<()>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Scrub {
    Time,
    Volume,
}

/// The player for `id` while the caller draws it each frame; dropped with the element.
pub fn player(
    id: impl Into<ElementId>,
    source: Source,
    label: impl Into<SharedString>,
    options: Options,
    window: &mut Window,
    cx: &mut App,
) -> Entity<VideoPlayer> {
    let label = label.into();
    // A holder that never notifies, so frames repaint only the player, not its caller.
    let holder = window.use_keyed_state(id, cx, |_, cx| {
        Holder(cx.new(|cx| VideoPlayer::new(source, label, options, cx)))
    });
    holder.read(cx).0.clone()
}

pub struct Holder(Entity<VideoPlayer>);

impl VideoPlayer {
    pub fn new(source: Source, label: SharedString, options: Options, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            source,
            label,
            options,
            state: State::Resolving,
            sink: None,
            frame: None,
            natural: None,
            duration: None,
            position: 0.,
            playing: false,
            ended: false,
            muted: false,
            volume: 1.,
            hovered: false,
            fullscreen: false,
            retrying: false,
            timeline: Rc::default(),
            volume_track: Rc::default(),
            frame_box: Rc::default(),
            scrubbing: None,
            focus: cx.focus_handle(),
            revision: None,
            reload_on_pause: false,
            shown_at: Rc::default(),
            menu_open: false,
            _tasks: Vec::new(),
        };
        this.load(cx);
        cx.on_release(|this, cx| this.retire(cx)).detach();
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.open(None, cx);
    }

    /// Loads the source, or `minted`, an address and revision already read for it.
    fn open(&mut self, minted: Option<(String, Option<String>)>, cx: &mut Context<Self>) {
        self.state = State::Resolving;
        self.frame = None;
        let source = self.source.clone();
        let client = crate::state::Stores::get(cx).client.clone();
        let autoplay = self.options.autoplay;
        let muted = self.options.layout == Layout::Thumbnail;
        self.muted = muted;
        let (sink, woken) = Sink::new();
        self.sink = Some(sink.clone());
        let open = cx.spawn(async move |this, cx| {
            // Loading GStreamer the first time scans its plugins; keep that off the UI thread.
            let missing = cx.background_executor().spawn(async { media::unavailable() }).await;
            if let Some(message) = missing {
                let _ = this.update(cx, |this, cx| this.fail(Some(message), cx));
                return;
            }
            let minted = match minted {
                Some(minted) => Some(minted),
                None => store::open_url_with_revision(&source, &client).await,
            };
            let Some((url, revision)) = minted else {
                let _ = this.update(cx, |this, cx| this.fail(None, cx));
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.revision = revision;
                match media::open(&url, sink) {
                    Ok(playback) => {
                        playback.set_volume(this.volume, this.muted);
                        if autoplay {
                            playback.play();
                            this.playing = true;
                        }
                        this.state = State::Ready(playback);
                    }
                    Err(message) => this.fail(Some(message), cx),
                }
                cx.notify();
            });
        });
        let updates = cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.take_update(cx)).is_err() {
                    return;
                }
            }
        });
        self._tasks = vec![open, updates];
        cx.notify();
    }

    /// A workspace change may have rewritten the file (`workspaceMutationId`): it loads again,
    /// once playback pauses, unless the server says the revision playing is still current.
    pub fn source_changed(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.source, Source::Asset(_)) {
            return;
        }
        if self.playing {
            self.reload_on_pause = true;
            return;
        }
        self.reload_on_pause = false;
        let (source, client) = (self.source.clone(), crate::state::Stores::get(cx).client.clone());
        let check = cx.spawn(async move |this, cx| {
            let minted = store::open_url_with_revision(&source, &client).await;
            let _ = this.update(cx, |this, cx| match minted {
                Some((_, Some(revision))) if this.revision.as_ref() == Some(&revision) => {}
                minted => {
                    this.natural = None;
                    this.duration = None;
                    this.position = 0.;
                    this.ended = false;
                    this.retire(cx);
                    this.open(minted, cx);
                }
            });
        });
        self._tasks.push(check);
    }

    /// Playback paused or ended: a change that waited for it loads now.
    fn paused(&mut self, cx: &mut Context<Self>) {
        if self.reload_on_pause {
            self.source_changed(cx);
        }
    }

    fn fail(&mut self, detail: Option<String>, cx: &mut Context<Self>) {
        self.state = State::Failed(detail);
        self.playing = false;
        self.retire(cx);
        self.frame = None;
        cx.notify();
    }

    /// The shown frame leaves GPUI's atlas once a newer one replaces it.
    fn retire(&mut self, cx: &mut App) {
        if let Some(Frame { image: Image::Bgra(image), .. }) = self.frame.take() {
            cx.drop_image(image, None);
        }
    }

    fn take_update(&mut self, cx: &mut Context<Self>) {
        let Some(sink) = &self.sink else { return };
        let update = sink.take();
        if let Some(error) = update.error {
            self.fail(Some(error), cx);
            return;
        }
        let State::Ready(playback) = &self.state else {
            if let Some(frame) = update.frame {
                self.retire(cx);
                self.natural.get_or_insert((frame.width, frame.height));
                self.frame = Some(frame);
            }
            return;
        };
        if update.moved || self.duration.is_none() {
            self.duration = playback.duration().or(self.duration);
        }
        if (update.moved || self.playing || update.frame.is_some())
            && let Some(position) = playback.position()
        {
            self.position = position;
        }
        if update.ended {
            self.playing = false;
            self.ended = true;
            if let Some(duration) = self.duration {
                self.position = duration;
            }
            self.paused(cx);
        }
        if let Some(frame) = update.frame {
            self.natural.get_or_insert((frame.width, frame.height));
            self.retire(cx);
            self.frame = Some(frame);
        }
        cx.notify();
    }

    fn playback(&self) -> Option<&dyn Playback> {
        match &self.state {
            State::Ready(playback) => Some(playback.as_ref()),
            _ => None,
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        let State::Ready(playback) = &self.state else { return };
        if self.playing {
            playback.pause();
        } else {
            if self.ended {
                playback.seek(0.);
            }
            playback.play();
        }
        if self.ended && !self.playing {
            self.position = 0.;
            self.ended = false;
        }
        self.playing = !self.playing;
        if !self.playing {
            self.paused(cx);
        }
        cx.notify();
    }

    fn seek_to(&mut self, seconds: f64, cx: &mut Context<Self>) {
        let Some(duration) = self.duration else { return };
        let seconds = seconds.clamp(0., duration);
        if let Some(playback) = self.playback() {
            playback.seek(seconds);
        }
        self.position = seconds;
        self.ended = false;
        cx.notify();
    }

    fn seek_at(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bounds = self.timeline.get();
        let width = f32::from(bounds.size.width).max(1.);
        let fraction = (f32::from(x - bounds.origin.x) / width).clamp(0., 1.) as f64;
        if let Some(duration) = self.duration {
            self.seek_to(duration * fraction, cx);
        }
    }

    fn volume_at(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bounds = self.volume_track.get();
        let width = f32::from(bounds.size.width).max(1.);
        self.volume = (f32::from(x - bounds.origin.x) / width).clamp(0., 1.) as f64;
        self.muted = self.volume == 0.;
        self.apply_volume();
        cx.notify();
    }

    fn apply_volume(&self) {
        if let Some(playback) = self.playback() {
            playback.set_volume(self.volume, self.muted);
        }
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        if !self.muted && self.volume == 0. {
            self.volume = 1.;
        }
        self.apply_volume();
        cx.notify();
    }

    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fullscreen = !self.fullscreen;
        if self.fullscreen != window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.retrying {
            return;
        }
        self.natural = None;
        self.duration = None;
        self.position = 0.;
        self.ended = false;
        self.load(cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let shift_only = Modifiers { shift: true, ..Modifiers::default() };
        if (keystroke.key == "f10" && keystroke.modifiers == shift_only) || (keystroke.key == "menu" && !keystroke.modifiers.modified()) {
            let bounds = self.shown_at.get();
            self.show_menu(point(bounds.left(), bounds.bottom()), window, cx);
            cx.stop_propagation();
            return;
        }
        if keystroke.modifiers.modified() {
            return;
        }
        match keystroke.key.as_str() {
            "space" | "k" => self.toggle(cx),
            "left" => self.seek_to(self.position - 5., cx),
            "right" => self.seek_to(self.position + 5., cx),
            "escape" if self.fullscreen => self.toggle_fullscreen(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// `MediaActions`' menu at `position`, when the caller gave the player one.
    fn show_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(actions) = &self.options.actions else { return };
        super::video_menu::show(actions, Some(&self.source), position, window, cx);
        self.menu_open = true;
        cx.notify();
    }

    /// The menu on a right-click, and the reference named while hovered.
    fn with_actions(&self, element: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(actions) = &self.options.actions else { return element };
        let shown_at = self.shown_at.clone();
        element
            .when(!self.menu_open, |d| d.tooltip(super::video_menu::code_tip(actions.tooltip())))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_menu(event.position, window, cx);
                }),
            )
            .child(
                canvas(move |bounds, _, _| shown_at.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
    }

    /// The frame's size in the caller's layout, once its own size is known.
    fn frame_size(&self) -> Option<Size<Pixels>> {
        let natural = self.natural?;
        let max = match self.options.layout {
            Layout::Within(max) => max,
            Layout::Fill => self.frame_box.get().size,
            Layout::Inline | Layout::Thumbnail => return None,
        };
        if self.fullscreen {
            return None;
        }
        let max = (f32::from(max.width).max(1.), f32::from(max.height).max(1.));
        // `w-auto` with `max-w`/`max-h`: never larger than the video itself.
        let scale = (max.0 / natural.0.max(1) as f32).min(max.1 / natural.1.max(1) as f32).min(1.);
        Some(size(px(natural.0 as f32 * scale), px(natural.1 as f32 * scale)))
    }

    /// Decode no larger than the frame draws, in device pixels.
    fn request_output_size(&self, shown: Size<Pixels>, window: &Window) {
        let (Some(natural), Some(playback)) = (self.natural, self.playback()) else {
            return;
        };
        let scale = window.scale_factor();
        let max = (
            (f32::from(shown.width) * scale).ceil() as u32,
            (f32::from(shown.height) * scale).ceil() as u32,
        );
        if max.0 == 0 || max.1 == 0 {
            return;
        }
        let (width, height) = media::fit(natural, max);
        playback.set_output_size(width, height);
    }

    fn render_frame(&self) -> AnyElement {
        match self.frame.as_ref().map(|frame| &frame.image) {
            Some(Image::Bgra(image)) => img(ImageSource::Render(image.clone()))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            #[cfg(target_os = "macos")]
            Some(Image::Surface(buffer)) => surface(buffer.0.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// Chromium's control panel: the timeline over a row of buttons and the time.
    fn render_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let ink = white();
        let hover = white().opacity(0.15);
        let duration = self.duration;
        let fraction = duration
            .filter(|d| *d > 0.)
            .map_or(0., |d| (self.position / d).clamp(0., 1.)) as f32;
        let time = match duration {
            Some(duration) => format!("{} / {}", audio_time(self.position), audio_time(duration)),
            None => audio_time(self.position),
        };
        let button = |id: &'static str, icon: Lucide, label: String| {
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
                .child(lucide(icon).size(px(18.)).text_color(ink))
        };
        let timeline = self.timeline.clone();
        let volume_track = self.volume_track.clone();
        let level = if self.muted { 0. } else { self.volume as f32 };
        let track = |fill: f32, measure: Rc<Cell<Bounds<Pixels>>>| {
            div()
                .relative()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(white().opacity(0.3))
                .child(
                    canvas(move |bounds, _, _| measure.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(relative(fill))
                        .rounded_full()
                        .bg(ink),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(-4.))
                        .left(relative(fill))
                        .ml(px(-6.))
                        .size(px(12.))
                        .rounded_full()
                        .bg(ink),
                )
        };
        v_flex()
            .id("video-controls")
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .pt(px(24.))
            .px(px(12.))
            .pb(px(6.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(black().opacity(0.), 0.),
                linear_color_stop(black().opacity(0.6), 1.),
            ))
            .text_color(ink)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("video-timeline")
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(track(fraction, timeline))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.scrubbing = Some(Scrub::Time);
                            this.seek_at(event.position.x, cx);
                        }),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(4.))
                    .child(
                        button(
                            "video-play",
                            if self.playing { Lucide::Pause } else { Lucide::Play },
                            (if self.playing { "Pause" } else { "Play" }).to_owned(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle(cx);
                        })),
                    )
                    .child(div().flex_none().tw(13., 16.).child(time))
                    .child(div().flex_1())
                    .child(
                        button(
                            "video-mute",
                            if self.muted { Lucide::VolumeX } else { Lucide::Volume2 },
                            (if self.muted { "Unmute" } else { "Mute" }).to_owned(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_mute(cx);
                        })),
                    )
                    .child(
                        div()
                            .id("video-volume")
                            .w(px(56.))
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .child(track(level, volume_track))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.scrubbing = Some(Scrub::Volume);
                                    this.volume_at(event.position.x, cx);
                                }),
                            ),
                    )
                    .child(
                        button(
                            "video-fullscreen",
                            if self.fullscreen { Lucide::Minimize } else { Lucide::Maximize },
                            (if self.fullscreen { "Exit full screen" } else { "Full screen" }).to_owned(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.toggle_fullscreen(window, cx);
                        })),
                    ),
            )
            .into_any_element()
    }

    /// The `<video>` box: black, the frame letterboxed, the controls over it.
    fn render_video(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let thumbnail = self.options.layout == Layout::Thumbnail;
        let show_controls = !thumbnail
            && (self.hovered || !self.playing || self.scrubbing.is_some() || self.fullscreen);
        let frame = self.render_frame();
        let shown = self.frame_size();
        if let Some(shown) = shown.or_else(|| Some(self.frame_box.get().size)) {
            self.request_output_size(shown, window);
        }
        let label = self.label.clone();
        let border = self.options.border.filter(|_| !self.fullscreen);
        let border_color = cx.theme().border;
        let base = div()
            .id("video")
            .when_some(border, |d, opacity| {
                d.rounded(px(8.)).border_1().border_color(border_color.opacity(opacity))
            })
            .debug_selector(move || format!("video {label}"))
            .relative()
            .overflow_hidden()
            .bg(black())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.hovered != *hovered || this.menu_open {
                    this.hovered = *hovered;
                    this.menu_open = false;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                match this.scrubbing {
                    Some(_) if event.pressed_button != Some(MouseButton::Left) => this.scrubbing = None,
                    Some(Scrub::Time) => this.seek_at(event.position.x, cx),
                    Some(Scrub::Volume) => this.volume_at(event.position.x, cx),
                    None => {}
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.scrubbing.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(frame)
            .when(show_controls, |d| d.child(self.render_controls(cx)));
        let base = if thumbnail { base } else { self.with_actions(base, cx) };
        let base = if thumbnail {
            base.size_full()
        } else {
            base.on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.toggle(cx);
            }))
        };
        match (self.options.layout, shown) {
            _ if self.fullscreen => base.size_full(),
            (Layout::Inline, _) => base.w_full().map(|mut d| {
                d.style().aspect_ratio = Some(16. / 9.);
                d
            }),
            (Layout::Within(_) | Layout::Fill, Some(shown)) => base.w(shown.width).h(shown.height),
            (Layout::Within(max), None) => base
                .w(max.width.min(px(32. * 16.)))
                .map(|mut d| {
                    d.style().aspect_ratio = Some(16. / 9.);
                    d
                }),
            (Layout::Fill, None) => base.w_full().map(|mut d| {
                d.style().aspect_ratio = Some(16. / 9.);
                d
            }),
            (Layout::Thumbnail, _) => base,
        }
    }

    /// The `role="alert"` card: the reason, "Retry video" and a way to open it elsewhere.
    fn render_failed(&self, detail: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut message = vec![t("Video unavailable")];
        if !self.label.is_empty() {
            message.push(self.label.to_string());
        }
        if let Some(detail) = detail {
            message.push(detail.to_owned());
        }
        let item = Item {
            name: self.label.clone(),
            kind: Kind::Video(Some(self.source.clone())),
            vector: false,
            snapshot: None,
            original_url: self.options.original_url.clone(),
        };
        let expanded = self.options.expanded_states;
        let retry = secondary_button(
            "video-retry",
            Lucide::RotateCw,
            t(if self.retrying { "Retrying…" } else { "Retry video" }),
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            cx.stop_propagation();
            this.retry(cx);
        }));
        let card = v_flex()
            .id("video-failed")
            .items_center()
            .justify_center()
            .gap_3()
            .rounded(px(8.))
            .border_1()
            .text_center()
            .tw_sm()
            .map(|d| {
                if expanded {
                    d.h(px(192.))
                        .w_full()
                        .max_w(px(32. * 16.))
                        .p_6()
                        .border_color(theme.border.opacity(0.7))
                        .bg(black())
                        .text_color(white())
                } else {
                    d.w_full()
                        .map(|mut d| {
                            d.style().aspect_ratio = Some(16. / 9.);
                            d
                        })
                        .p_4()
                        .border_color(theme.border.opacity(0.4))
                        .bg(theme.muted.opacity(0.4))
                        .text_color(theme.muted_foreground)
                }
            })
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|this, _: &bool, _, cx| {
                if this.menu_open {
                    this.menu_open = false;
                    cx.notify();
                }
            }))
            .child(
                h_flex()
                    .max_w_full()
                    .gap(px(6.))
                    .child(lucide(Lucide::TriangleAlert).size(px(14.)).flex_none())
                    .child(div().min_w_0().child(message.join(" · "))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .child(retry)
                    .children(open_media_link(&item, cx)),
            );
        self.with_actions(card, cx).into_any_element()
    }
}

impl Render for VideoPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let measure = self.frame_box.clone();
        let fill = self.options.layout == Layout::Fill;
        // A new box size lays the frame out again on the next frame.
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            if measure.get() != bounds {
                measure.set(bounds);
                window.refresh();
            }
        };
        let content: AnyElement = match &self.state {
            State::Failed(detail) if self.options.layout != Layout::Thumbnail => {
                let detail = detail.clone();
                self.render_failed(detail.as_deref(), cx)
            }
            State::Failed(_) => div().size_full().bg(black()).into_any_element(),
            State::Resolving if self.frame.is_none() && self.options.layout != Layout::Thumbnail => {
                let label = t("Loading video");
                div()
                    .id("video-loading")
                    .debug_selector(move || label.clone())
                    .w_full()
                    .map(|mut d| {
                        d.style().aspect_ratio = Some(16. / 9.);
                        d
                    })
                    .rounded(px(8.))
                    .bg(theme.muted.opacity(0.6))
                    .into_any_element()
            }
            _ => self.render_video(window, cx).into_any_element(),
        };
        if self.fullscreen {
            let viewport = window.viewport_size();
            return deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("video-fullscreen-layer")
                        .occlude()
                        .w(viewport.width)
                        .h(viewport.height)
                        .bg(black())
                        .child(content),
                ),
            )
            .with_priority(4)
            .into_any_element();
        }
        if fill {
            return div()
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(canvas(measure, |_, _, _, _| {}).absolute().size_full())
                .child(content)
                .into_any_element();
        }
        content
    }
}

/// `MediaVideoPlayer` with `onOpen`: the first frame and a play button that opens `item`.
pub fn thumbnail(
    player: Entity<VideoPlayer>,
    label: &str,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = if label.is_empty() {
        t("Play video")
    } else {
        t_with("Play {name}", &[("name", label)])
    };
    div()
        .id(SharedString::from(format!("video-open-{}", player.entity_id())))
        .relative()
        .size_full()
        .child(player)
        .child(
            div()
                .id("video-open-button")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(tip(label))
                .child(
                    div()
                        .size(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(black().opacity(0.5))
                        .child(svg().path("app-icons/PlayFilled.svg").size(px(16.)).text_color(white())),
                ),
        )
        .on_click(move |_, window, cx| on_open(window, cx))
}

#[cfg(test)]
mod tests {
    use crate::media::fit;

    #[test]
    fn decoding_never_exceeds_what_shows() {
        assert_eq!(fit((3840, 2160), (1200, 800)), (1200, 675));
        assert_eq!(fit((640, 360), (1200, 800)), (640, 360));
    }
}
