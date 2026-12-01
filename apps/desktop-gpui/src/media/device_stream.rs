//! A device's screen and input (`client-runtime/src/device/stream.ts`'s
//! `createDeviceStreamClient`), through the environment's device hub behind a media ticket:
//! iOS (and Simlock hosts) as serve-sim's AVCC feed with its HID input socket and an MJPEG
//! fallback, Android as serve-emu's SEMU feed with input on the same socket. H.264 decodes
//! through the platform decoder (`media::h264_decoder`); JPEG through `image`.
//!
//! WebRTC-only hosts (Expo simulators, serve-emu advertising WebRTC) stream through
//! `media::webrtc`, into the same decoders; input keeps its socket.

use super::h264::{self, AvccDemuxer, ChunkKind};
use super::{Decoder, Frame, Sink};
use crate::client::ClientHandle;
use crate::i18n::{t, t_ctx, t_with};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

const RETRY_DELAY: Duration = Duration::from_secs(1);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(15);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const HOME_DOUBLE_TAP: Duration = Duration::from_millis(400);
/// serve-emu's `MAX_TEXT_BYTES` and its queue depth.
const ANDROID_MAX_TEXT_BYTES: usize = 300;
const ANDROID_MAX_TEXT_CHUNKS: usize = 64;
/// `EMPTY_DEVICE_STATE.hubBasePath`.
const HUB_BASE_PATH: &str = "/api/device-hub";

const IOS_MSG_TOUCH: u8 = 0x03;
const IOS_MSG_BUTTON: u8 = 0x04;
const IOS_MSG_KEY: u8 = 0x06;
const IOS_MSG_ORIENTATION: u8 = 0x07;
const IOS_TAG_SCREEN_CONFIG: u8 = 0x82;
const IOS_TAG_INPUT_ADMITTED: u8 = 0x83;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub platform: String,
    pub device_id: String,
    pub host_id: String,
    /// The host serves only serve-sim's stream and input socket (Simlock).
    pub serve_sim_only: bool,
}

impl Target {
    fn avcc(&self) -> bool {
        self.platform == "ios" || self.serve_sim_only
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Streaming,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    PortraitUpsideDown,
    LandscapeLeft,
    LandscapeRight,
}

impl Orientation {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "portrait" => Self::Portrait,
            "portrait_upside_down" => Self::PortraitUpsideDown,
            "landscape_left" => Self::LandscapeLeft,
            "landscape_right" => Self::LandscapeRight,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::PortraitUpsideDown => "portrait_upside_down",
            Self::LandscapeLeft => "landscape_left",
            Self::LandscapeRight => "landscape_right",
        }
    }

    pub fn landscape(self) -> bool {
        matches!(self, Self::LandscapeLeft | Self::LandscapeRight)
    }

    /// `IOS_ORIENTATIONS`' next step.
    fn next(self) -> Self {
        match self {
            Self::Portrait => Self::LandscapeLeft,
            Self::LandscapeLeft => Self::PortraitUpsideDown,
            Self::PortraitUpsideDown => Self::LandscapeRight,
            Self::LandscapeRight => Self::Portrait,
        }
    }
}

/// `DeviceScreenSize`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub width: f32,
    pub height: f32,
    pub orientation: Orientation,
}

impl Screen {
    /// `screenConfigSchema`, with `inputUnavailable`.
    fn parse(value: &Value) -> Option<(Self, bool)> {
        let width = value.get("width")?.as_f64().filter(|w| *w > 0.)? as f32;
        let height = value.get("height")?.as_f64().filter(|h| *h > 0.)? as f32;
        let orientation = Orientation::parse(value.get("orientation")?.as_str()?)?;
        let unavailable = value.get("inputUnavailable").and_then(Value::as_bool) == Some(true);
        Some((Self { width, height, orientation }, unavailable))
    }
}

/// `screenAspect`: width over height as the device shows it.
pub fn aspect(platform: &str, screen: Option<Screen>) -> f32 {
    let Some(screen) = screen else {
        return if platform == "ios" { 9. / 19.5 } else { 9. / 20. };
    };
    let (long, short) = (screen.width.max(screen.height), screen.width.min(screen.height));
    if screen.orientation.landscape() { long / short } else { short / long }
}

/// `screenRotation`: serve-sim sends portrait framebuffers even when iOS reports landscape.
pub fn rotation(platform: &str, screen: Option<Screen>) -> i32 {
    let Some(screen) = screen.filter(|s| platform == "ios" && s.width <= s.height) else {
        return 0;
    };
    match screen.orientation {
        Orientation::LandscapeLeft => 90,
        Orientation::LandscapeRight => -90,
        Orientation::PortraitUpsideDown => 180,
        Orientation::Portrait => 0,
    }
}

/// `fitDeviceFrame`: the largest box of `aspect` in the area left of the controls rail.
pub fn fit_frame(aspect: f32, width: f32, height: f32, right_inset: f32) -> (f32, f32) {
    let available = (width - right_inset).max(0.);
    if available == 0. || height == 0. {
        return (0., 0.);
    }
    if height * aspect <= available {
        (height * aspect, height)
    } else {
        (available, available / aspect)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Status(Status, Option<String>),
    Screen(Screen),
    /// `onInputConnected`.
    Input(bool, Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Begin,
    Move,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Home,
    Back,
    Recents,
}

/// What the viewer asks of the device.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// Normalized 0..1 coordinates in the displayed frame.
    Touch(Phase, f32, f32),
    /// A GPUI key name, its typed text, and whether it went down.
    Key { key: String, text: Option<String>, down: bool },
    /// A modifier's HID usage (Shift, Control, Option, Command) going down or up.
    Modifier { usage: u8, down: bool },
    /// Android only: pasted text.
    Text(String),
    Button(Button),
    Rotate,
    Reconnect,
}

/// A running stream; dropping it stops every connection it holds.
pub struct Stream {
    commands: async_channel::Sender<Input>,
}

impl Stream {
    /// Starts streaming `target`; frames land in `sink`, everything else in the receiver.
    pub fn start(
        client: &ClientHandle,
        target: Target,
        sink: Arc<Sink>,
    ) -> (Self, async_channel::Receiver<Event>) {
        let (commands, inbox) = async_channel::unbounded();
        let (events, outbox) = async_channel::unbounded();
        let session_client = client.clone();
        let _ = client.spawn(async move {
            session(session_client, target, sink, events, inbox).await;
        });
        (Self { commands }, outbox)
    }

    pub fn send(&self, input: Input) {
        let _ = self.commands.try_send(input);
    }
}

/// `DeviceHubAccess`: where the hub is, and the ticket its requests carry.
#[derive(Clone, Debug)]
pub struct Access {
    http_base: String,
    ws_base: String,
    query: Vec<(String, String)>,
}

impl Access {
    pub fn new(origin: &str, ticket: &str, host_id: &str) -> Self {
        let http_base = format!("{}{HUB_BASE_PATH}", origin.trim_end_matches('/'));
        let ws_base = http_base.replacen("http", "ws", 1);
        Self {
            http_base,
            ws_base,
            query: vec![("wsTicket".into(), ticket.into()), ("hostId".into(), host_id.into())],
        }
    }

    /// `withDeviceHubQuery`.
    fn with_query(&self, url: String) -> String {
        let query: String = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(self.query.iter())
            .finish();
        let separator = if url.contains('?') { '&' } else { '?' };
        format!("{url}{separator}{query}")
    }

    pub(crate) fn http(&self, vendor: &str, path: &str) -> String {
        self.with_query(format!("{}{vendor}{path}", self.http_base))
    }

    fn ws(&self, vendor: &str, path: &str) -> String {
        self.with_query(format!("{}{vendor}{path}", self.ws_base))
    }
}

enum Outcome {
    Unauthorized,
    Failed(String),
}

/// `encodeURIComponent`.
pub(crate) fn device_query(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub(crate) async fn access(client: &ClientHandle, host_id: &str) -> Result<Access, String> {
    let ticket = crate::voice::wire::media_ticket(client).await.map_err(|e| e.message())?;
    let origin = client.origin().recv().await.map_err(|_| "Not connected".to_owned())?;
    Ok(Access::new(&origin, &ticket, host_id))
}

async fn session(
    client: ClientHandle,
    target: Target,
    sink: Arc<Sink>,
    events: async_channel::Sender<Event>,
    commands: async_channel::Receiver<Input>,
) {
    loop {
        let _ = events.send(Event::Status(Status::Connecting, None)).await;
        let outcome = match access(&client, &target.host_id).await {
            Ok(access) => run(&access, &target, &sink, &events, &commands).await,
            Err(detail) => Some(Outcome::Failed(detail)),
        };
        match outcome {
            None => return,
            // An expired ticket: a new one starts a new session.
            Some(Outcome::Unauthorized) => {
                let _ = events.send(Event::Input(false, None)).await;
                tokio::time::sleep(RETRY_DELAY).await;
                continue;
            }
            Some(Outcome::Failed(detail)) => {
                let _ = events.send(Event::Input(false, Some(detail.clone()))).await;
                let _ = events.send(Event::Status(Status::Error, Some(detail))).await;
                loop {
                    match commands.recv().await {
                        Ok(Input::Reconnect) => break,
                        Ok(_) => {}
                        Err(_) => return,
                    }
                }
            }
        }
    }
}

/// `frameReceived`: the first frame of a session says it streams.
struct Live {
    first_frame: tokio::sync::watch::Sender<bool>,
    events: async_channel::Sender<Event>,
}

impl Live {
    fn frame(&self) {
        if !*self.first_frame.borrow() {
            self.first_frame.send_replace(true);
            let _ = self.events.try_send(Event::Status(Status::Streaming, None));
        }
    }
}

/// What the input side knows: the screen, and whether serve-sim admitted this viewer.
#[derive(Default)]
struct Shared {
    screen: Option<Screen>,
    admitted: bool,
    input_unavailable: bool,
    last_home: Option<Instant>,
}

type Outgoing = tokio::sync::mpsc::UnboundedSender<Message>;

/// One connected session: video, input and commands until one of them gives up.
async fn run(
    access: &Access,
    target: &Target,
    sink: &Arc<Sink>,
    events: &async_channel::Sender<Event>,
    commands: &async_channel::Receiver<Input>,
) -> Option<Outcome> {
    let shared = Arc::new(Mutex::new(Shared::default()));
    let (out, out_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let out_rx = Arc::new(tokio::sync::Mutex::new(out_rx));
    let (decoded, decoded_woken) = Sink::new();
    let (first_frame, mut streaming) = tokio::sync::watch::channel(false);
    let live = Live {
        first_frame,
        events: events.clone(),
    };
    let video = async {
        if target.avcc() {
            ios_video(access, target, sink, &decoded, events, &live, &shared).await
        } else {
            android(access, target, &decoded, events, &shared, out_rx.clone()).await
        }
    };
    let input = async {
        if target.avcc() {
            ios_input(access, target, events, &shared, out_rx.clone()).await
        } else {
            std::future::pending().await
        }
    };
    let forward = forward(target, sink, &decoded, decoded_woken, events, &shared, &live);
    let deadline = async {
        let arrived = tokio::time::timeout(FIRST_FRAME_TIMEOUT, async {
            streaming.wait_for(|live| *live).await.is_ok()
        })
        .await;
        if arrived.is_err() {
            return Outcome::Failed(t("No video received from the device. Reconnect to try again."));
        }
        std::future::pending().await
    };
    let control = async {
        while let Ok(input) = commands.recv().await {
            if input == Input::Reconnect {
                return Some(());
            }
            send_input(target, &shared, &out, input);
        }
        None
    };
    tokio::select! {
        outcome = video => Some(outcome),
        outcome = input => Some(outcome),
        outcome = forward => Some(outcome),
        outcome = deadline => Some(outcome),
        reconnect = control => reconnect.map(|_| Outcome::Unauthorized),
    }
}

/// Decoded frames to the viewer; the first one says the stream is live.
async fn forward(
    target: &Target,
    sink: &Arc<Sink>,
    decoded: &Arc<Sink>,
    woken: async_channel::Receiver<()>,
    events: &async_channel::Sender<Event>,
    shared: &Arc<Mutex<Shared>>,
    live: &Live,
) -> Outcome {
    while woken.recv().await.is_ok() {
        let update = decoded.take();
        if let Some(error) = update.error {
            return Outcome::Failed(t_with("Video decoder: {message}", &[("message", &error)]));
        }
        let Some(frame) = update.frame else { continue };
        if !target.avcc() {
            let screen = Screen {
                width: frame.width as f32,
                height: frame.height as f32,
                orientation: if frame.width > frame.height {
                    Orientation::LandscapeLeft
                } else {
                    Orientation::Portrait
                },
            };
            let changed = shared.lock().map(|mut s| s.screen.replace(screen) != Some(screen)).unwrap_or(false);
            if changed {
                let _ = events.send(Event::Screen(screen)).await;
            }
        }
        sink.frame(frame);
        live.frame();
    }
    std::future::pending().await
}

fn http() -> reqwest::Client {
    crate::client::server_http()
}

/// A JPEG (a seed or an MJPEG part) as a frame, turned as the screen shows.
async fn jpeg_frame(bytes: Vec<u8>, degrees: i32) -> Option<Frame> {
    tokio::task::spawn_blocking(move || {
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?;
        let decoded = match degrees {
            90 => decoded.rotate90(),
            180 => decoded.rotate180(),
            -90 => decoded.rotate270(),
            _ => decoded,
        };
        let (width, height) = (decoded.width(), decoded.height());
        let mut pixels = decoded.into_rgba8().into_raw();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Frame::bgra(width, height, pixels)
    })
    .await
    .ok()
    .flatten()
}

/// serve-sim's AVCC feed, retried after each drop; MJPEG when H.264 cannot decode here.
async fn ios_video(
    access: &Access,
    target: &Target,
    sink: &Arc<Sink>,
    decoded: &Arc<Sink>,
    events: &async_channel::Sender<Event>,
    live: &Live,
    shared: &Arc<Mutex<Shared>>,
) -> Outcome {
    let device = device_query(&target.device_id);
    let url = access.http("/vendor/serve-sim", &format!("/helper/{device}/stream.avcc"));
    let turned = || rotation(&target.platform, shared.lock().ok().and_then(|s| s.screen));
    loop {
        let mut demuxer = AvccDemuxer::default();
        let mut decoder: Option<Box<dyn Decoder>> = None;
        let mut parameters = Vec::new();
        let mut length_size = 4;
        let mut decoded_any = false;
        let mut lease_end = None;
        let mut retry_detail = None;
        match http().get(&url).send().await {
            Ok(response) if matches!(response.status().as_u16(), 401 | 403) => {
                return Outcome::Unauthorized;
            }
            Ok(response) if response.status().as_u16() == 409 => {
                let body: Value = response.json().await.unwrap_or_default();
                if body.get("error").and_then(Value::as_str) == Some("stream_transport_locked")
                    && body.get("transport").and_then(Value::as_str) == Some("webrtc")
                {
                    // `switchToWebRtc`: a locked transport is WebRTC whatever `/api` says.
                    let settings = probe(access, target).await.filter(|(webrtc, _)| *webrtc).map(|(_, s)| s);
                    let _ = events.send(Event::Status(Status::Connecting, Some(t("Switching to WebRTC.")))).await;
                    return webrtc_video(access, target, decoded, events, shared, settings.unwrap_or_default()).await;
                }
                retry_detail = Some("stream 409".to_owned());
            }
            Ok(mut response) if response.status().is_success() => loop {
                let read = tokio::time::timeout(FIRST_FRAME_TIMEOUT, response.chunk()).await;
                let bytes = match read {
                    Err(_) => {
                        retry_detail = Some(t("Device stream stopped receiving video. Reconnecting…"));
                        break;
                    }
                    Ok(Err(error)) => {
                        retry_detail = Some(error.to_string());
                        break;
                    }
                    Ok(Ok(None)) => break,
                    Ok(Ok(Some(bytes))) => bytes,
                };
                for chunk in demuxer.push(&bytes) {
                    match chunk.kind {
                        ChunkKind::Seed if !decoded_any => {
                            if let Some(frame) = jpeg_frame(chunk.payload, turned()).await {
                                sink.frame(frame);
                                live.frame();
                            }
                        }
                        ChunkKind::Seed => {}
                        ChunkKind::Description => {
                            parameters = h264::avcc_parameter_sets(&chunk.payload).unwrap_or_default();
                            length_size = h264::avcc_length_size(&chunk.payload);
                            if decoder.is_none() {
                                match super::h264_decoder(decoded.clone()) {
                                    Ok(created) => decoder = Some(created),
                                    Err(_) if target.serve_sim_only => {
                                        let codec = h264::codec_string(&chunk.payload);
                                        return Outcome::Failed(t_with(
                                            "This browser cannot decode this device's {codec} stream.",
                                            &[("codec", &codec)],
                                        ));
                                    }
                                    Err(_) => return mjpeg(access, target, sink, live, shared).await,
                                }
                            }
                        }
                        ChunkKind::Keyframe | ChunkKind::Delta => {
                            let key = chunk.kind == ChunkKind::Keyframe;
                            let (Some(decoder), Some(mut unit)) =
                                (decoder.as_mut(), h264::avcc_to_annex_b(&chunk.payload, length_size))
                            else {
                                continue;
                            };
                            if key {
                                unit.splice(0..0, parameters.iter().copied());
                            }
                            decoder.set_rotation(turned());
                            if decoder.decode(&unit, key).is_err() {
                                if target.serve_sim_only {
                                    retry_detail = Some(t("Video decoder fell behind. Reconnecting…"));
                                    break;
                                }
                                return mjpeg(access, target, sink, live, shared).await;
                            }
                            decoded_any = true;
                        }
                        ChunkKind::End => {
                            let reason: Option<Value> = serde_json::from_slice(&chunk.payload).ok();
                            lease_end = Some(
                                reason
                                    .as_ref()
                                    .and_then(|r| r.get("reason")?.as_str().map(str::to_owned))
                                    .unwrap_or_else(|| "ended".into()),
                            );
                        }
                    }
                }
                if retry_detail.is_some() {
                    break;
                }
            },
            Ok(response) => retry_detail = Some(format!("stream {}", response.status().as_u16())),
            Err(error) => retry_detail = Some(error.to_string()),
        }
        if let Some(reason) = lease_end {
            return Outcome::Failed(lease_ended(&reason));
        }
        drop(decoder);
        let _ = events.send(Event::Status(Status::Connecting, retry_detail)).await;
        tokio::time::sleep(RETRY_DELAY).await;
    }
}

fn lease_ended(reason: &str) -> String {
    t_with("Device lease ended: {reason}", &[("reason", reason)])
}

/// The JPEGs of a `multipart/x-mixed-replace` body, by their start and end markers.
#[derive(Default)]
pub struct JpegScanner {
    buffer: Vec<u8>,
}

impl JpegScanner {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.buffer.extend_from_slice(bytes);
        let mut images = Vec::new();
        loop {
            let Some(start) = self.buffer.windows(2).position(|w| w == [0xff, 0xd8]) else {
                let keep = self.buffer.len().min(1);
                self.buffer.drain(..self.buffer.len() - keep);
                break;
            };
            let Some(end) = self.buffer[start + 2..].windows(2).position(|w| w == [0xff, 0xd9]) else {
                self.buffer.drain(..start);
                break;
            };
            let end = start + 2 + end + 2;
            images.push(self.buffer[start..end].to_vec());
            self.buffer.drain(..end);
        }
        images
    }
}

/// `fallBackToMjpeg`: serve-sim's JPEG stream, newest picture first.
async fn mjpeg(
    access: &Access,
    target: &Target,
    sink: &Arc<Sink>,
    live: &Live,
    shared: &Arc<Mutex<Shared>>,
) -> Outcome {
    let device = device_query(&target.device_id);
    let url = access.http("/vendor/serve-sim", &format!("/helper/{device}/stream.mjpeg"));
    let failure = t("Could not receive the device stream. Reconnect to try again.");
    let Ok(mut response) = http().get(&url).send().await else {
        return Outcome::Failed(failure);
    };
    if matches!(response.status().as_u16(), 401 | 403) {
        return Outcome::Unauthorized;
    }
    if !response.status().is_success() {
        return Outcome::Failed(failure);
    }
    let mut scanner = JpegScanner::default();
    while let Ok(Ok(Some(bytes))) = tokio::time::timeout(FIRST_FRAME_TIMEOUT, response.chunk()).await {
        let Some(latest) = scanner.push(&bytes).pop() else { continue };
        let degrees = rotation(&target.platform, shared.lock().ok().and_then(|s| s.screen));
        if let Some(frame) = jpeg_frame(latest, degrees).await {
            sink.frame(frame);
            live.frame();
        }
    }
    Outcome::Failed(failure)
}

/// `primeIosHelper`: serve-sim's helper starts capturing once its MJPEG endpoint is touched.
async fn prime(access: &Access, target: &Target) -> Option<Outcome> {
    let device = device_query(&target.device_id);
    let url = access.http("/vendor/serve-sim", &format!("/helper/{device}/stream.mjpeg"));
    let request = async {
        let mut response = http().get(&url).send().await.ok()?;
        if matches!(response.status().as_u16(), 401 | 403) {
            return Some(Outcome::Unauthorized);
        }
        let _ = response.chunk().await;
        None
    };
    tokio::time::timeout(Duration::from_secs(2), request).await.ok().flatten()
}

/// serve-sim's HID socket: screen config in, touches and keys out, reconnected after drops.
async fn ios_input(
    access: &Access,
    target: &Target,
    events: &async_channel::Sender<Event>,
    shared: &Arc<Mutex<Shared>>,
    outgoing: Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Message>>>,
) -> Outcome {
    let device = device_query(&target.device_id);
    let url = access.ws("/vendor/serve-sim", &format!("/helper/ws?device={device}"));
    loop {
        if !target.serve_sim_only
            && let Some(outcome) = prime(access, target).await
        {
            return outcome;
        }
        if let Ok(mut state) = shared.lock() {
            state.admitted = false;
            state.input_unavailable = false;
        }
        let (code, reason) = match tokio_tungstenite::connect_async(url.as_str()).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(response))
                if matches!(response.status().as_u16(), 401 | 403) =>
            {
                return Outcome::Unauthorized;
            }
            // A rejected upgrade is the browser's 1006; with a ticket it means renew it.
            Err(_) => return Outcome::Unauthorized,
            Ok((socket, _)) => {
                let (mut write, mut read) = socket.split();
                let mut outgoing = outgoing.lock().await;
                let closed = loop {
                    tokio::select! {
                        message = read.next() => match message {
                            Some(Ok(Message::Binary(bytes))) => {
                                if let Some(event) = ios_message(&bytes, shared) {
                                    for event in event {
                                        let _ = events.send(event).await;
                                    }
                                }
                            }
                            Some(Ok(Message::Close(frame))) => {
                                break frame.map(|f| (u16::from(f.code), f.reason.to_string()));
                            }
                            Some(Ok(_)) => {}
                            Some(Err(_)) | None => break None,
                        },
                        packet = outgoing.recv() => match packet {
                            Some(packet) => { let _ = write.send(packet).await; }
                            None => break None,
                        },
                    }
                };
                closed.unwrap_or((1006, String::new()))
            }
        };
        if let Ok(mut state) = shared.lock() {
            state.admitted = false;
        }
        if code == 4001 {
            let reason = if reason.is_empty() {
                t_ctx("ended", "device lease end reason")
            } else {
                reason
            };
            return Outcome::Failed(lease_ended(&reason));
        }
        if code == 1008 || code == 4401 {
            return Outcome::Unauthorized;
        }
        let detail = if reason.is_empty() {
            if code == 1006 { "input socket refused".to_owned() } else { format!("closed {code}") }
        } else {
            reason
        };
        let _ = events.send(Event::Input(false, Some(detail))).await;
        tokio::time::sleep(RETRY_DELAY).await;
    }
}

/// One serve-sim socket message: admission or the screen's configuration.
fn ios_message(bytes: &[u8], shared: &Arc<Mutex<Shared>>) -> Option<Vec<Event>> {
    let mut state = shared.lock().ok()?;
    match *bytes.first()? {
        IOS_TAG_INPUT_ADMITTED => {
            state.admitted = true;
            Some(vec![Event::Input(!state.input_unavailable, None)])
        }
        IOS_TAG_SCREEN_CONFIG => {
            let payload: Value = serde_json::from_slice(&bytes[1..]).ok()?;
            let (screen, unavailable) = Screen::parse(&payload)?;
            state.input_unavailable = unavailable;
            state.screen = Some(screen);
            let detail = unavailable.then(|| t("Simulator input is unavailable"));
            Some(vec![
                Event::Input(state.admitted && !unavailable, detail),
                Event::Screen(screen),
            ])
        }
        _ => None,
    }
}

/// `probeStreamSettings`: the hub's `/api` says whether it streams WebRTC only, and with which
/// ICE servers.
async fn probe(access: &Access, target: &Target) -> Option<(bool, super::webrtc::Settings)> {
    let device = device_query(&target.device_id);
    let vendor = if target.avcc() { "/vendor/serve-sim" } else { "/vendor/serve-emu" };
    let url = access.http(vendor, &format!("/api?device={device}"));
    let probe = async {
        let response = http().get(&url).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let api: Value = response.json().await.ok()?;
        super::webrtc::parse_settings(&api)
    };
    tokio::time::timeout(PROBE_TIMEOUT, probe).await.ok().flatten()
}

/// `readWebRtc`, reconnected after each failure until the hub refuses the ticket.
async fn webrtc_video(
    access: &Access,
    target: &Target,
    decoded: &Arc<Sink>,
    events: &async_channel::Sender<Event>,
    shared: &Arc<Mutex<Shared>>,
    settings: super::webrtc::Settings,
) -> Outcome {
    let mut gathering = super::webrtc::GATHERING;
    let turned = {
        let (shared, platform) = (shared.clone(), target.platform.clone());
        move || rotation(&platform, shared.lock().ok().and_then(|s| s.screen))
    };
    loop {
        match super::webrtc::read(access, target, &settings, decoded, &turned, &super::h264_decoder, &mut gathering).await {
            super::webrtc::Ended::Unauthorized => return Outcome::Unauthorized,
            super::webrtc::Ended::Retry(detail) => {
                let _ = events.send(Event::Status(Status::Connecting, Some(detail))).await;
                tokio::time::sleep(RETRY_DELAY).await;
            }
        }
    }
}

/// serve-emu's socket: SEMU video in, input out, reconnected after drops.
async fn android(
    access: &Access,
    target: &Target,
    decoded: &Arc<Sink>,
    events: &async_channel::Sender<Event>,
    shared: &Arc<Mutex<Shared>>,
    outgoing: Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Message>>>,
) -> Outcome {
    if let Some((true, settings)) = probe(access, target).await {
        // `connectAndroid(true)`: the socket carries only input while WebRTC brings the video.
        tokio::select! {
            outcome = android_socket(access, target, None, events, shared, outgoing) => return outcome,
            outcome = webrtc_video(access, target, decoded, events, shared, settings) => return outcome,
        }
    }
    android_socket(access, target, Some(decoded), events, shared, outgoing).await
}

/// serve-emu's socket, with its SEMU video unless `decoded` is `None`.
async fn android_socket(
    access: &Access,
    target: &Target,
    decoded: Option<&Arc<Sink>>,
    events: &async_channel::Sender<Event>,
    shared: &Arc<Mutex<Shared>>,
    outgoing: Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Message>>>,
) -> Outcome {
    let device = device_query(&target.device_id);
    let video = if decoded.is_some() { "frame-meta=1" } else { "video=0" };
    let url = access.ws("/vendor/serve-emu", &format!("/ws?device={device}&{video}"));
    loop {
        let (code, reason) = match tokio_tungstenite::connect_async(url.as_str()).await {
            Err(_) => return Outcome::Unauthorized,
            Ok((socket, _)) => {
                if let Ok(mut state) = shared.lock() {
                    state.admitted = true;
                }
                if decoded.is_some() {
                    let _ = events.send(Event::Status(Status::Connecting, None)).await;
                }
                let _ = events.send(Event::Input(true, None)).await;
                let (mut write, mut read) = socket.split();
                let mut outgoing = outgoing.lock().await;
                let mut decoder: Option<Box<dyn Decoder>> = None;
                let reset = || Message::text(json!({"type": "reset-video", "ack": false}).to_string());
                let closed = loop {
                    tokio::select! {
                        message = read.next() => match message {
                            Some(Ok(Message::Text(_) | Message::Binary(_))) if decoded.is_none() => {}
                            Some(Ok(Message::Text(text))) => {
                                let session: Option<Value> = serde_json::from_str(&text).ok();
                                if session.and_then(|s| s.get("type")?.as_str().map(str::to_owned)).as_deref() == Some("video-session") {
                                    decoder = None;
                                    let _ = write.send(reset()).await;
                                }
                            }
                            Some(Ok(Message::Binary(bytes))) => {
                                let packet = h264::parse_semu(&bytes);
                                let (scanned_key, sps) = h264::scan(packet.data);
                                let key = packet.key.unwrap_or(scanned_key);
                                let Some(decoded) = decoded else { continue };
                                if decoder.is_none() {
                                    if sps.is_some() && key {
                                        match super::h264_decoder(decoded.clone()) {
                                            Ok(created) => decoder = Some(created),
                                            Err(_) => {
                                                let codec = sps.map(h264::codec_string).unwrap_or_default();
                                                return Outcome::Failed(t_with("This browser cannot decode {codec}.", &[("codec", &codec)]));
                                            }
                                        }
                                    } else {
                                        let _ = write.send(reset()).await;
                                        continue;
                                    }
                                }
                                if let Some(active) = decoder.as_mut()
                                    && active.decode(packet.data, key).is_err()
                                {
                                    decoder = None;
                                    let _ = events.send(Event::Status(Status::Connecting, Some(t("Video decoder restarted.")))).await;
                                    let _ = write.send(reset()).await;
                                }
                            }
                            Some(Ok(Message::Close(frame))) => {
                                break frame.map(|f| (u16::from(f.code), f.reason.to_string()));
                            }
                            Some(Ok(_)) => {}
                            Some(Err(_)) | None => break None,
                        },
                        packet = outgoing.recv() => match packet {
                            Some(packet) => { let _ = write.send(packet).await; }
                            None => break None,
                        },
                    }
                };
                closed.unwrap_or((1006, String::new()))
            }
        };
        if let Ok(mut state) = shared.lock() {
            state.admitted = false;
        }
        let detail = if reason.is_empty() { format!("closed {code}") } else { reason.clone() };
        let _ = events.send(Event::Input(false, Some(detail))).await;
        if code == 1008 || code == 4401 || code == 1006 {
            return Outcome::Unauthorized;
        }
        let _ = events
            .send(Event::Status(Status::Connecting, (!reason.is_empty()).then_some(reason)))
            .await;
        tokio::time::sleep(RETRY_DELAY).await;
    }
}

/// `captureDeviceScreenshot`: the hub's PNG of the screen.
pub async fn screenshot(client: &ClientHandle, target: &Target) -> Result<Vec<u8>, String> {
    let access = access(client, &target.host_id).await?;
    let vendor = if target.platform == "ios" { "/vendor/serve-sim" } else { "/vendor/serve-emu" };
    let device = device_query(&target.device_id);
    let url = access.http(vendor, &format!("/api/screenshot?device={device}"));
    let failed = |status: u16| {
        t_with("Screenshot capture failed ({status}). Try again.", &[("status", &status.to_string())])
    };
    let response = http()
        .post(&url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| failed(0))?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        return Err(failed(status));
    }
    let bytes = response.bytes().await.map_err(|_| failed(status))?;
    extract_png(&bytes)
        .map(<[u8]>::to_vec)
        .ok_or_else(|| "The device returned an incomplete screenshot. Try again.".to_owned())
}

/// `extractPng`: the PNG from its signature through its `IEND` chunk.
pub fn extract_png(bytes: &[u8]) -> Option<&[u8]> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    let start = bytes.windows(8).position(|w| w == SIGNATURE)?;
    let mut at = start + 8;
    loop {
        let length = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize;
        let kind = bytes.get(at + 4..at + 8)?;
        let end = at.checked_add(12)?.checked_add(length)?;
        bytes.get(..end)?;
        if kind == b"IEND" {
            return Some(&bytes[start..end]);
        }
        at = end;
    }
}

fn tagged(tag: u8, payload: Value) -> Message {
    let mut bytes = vec![tag];
    bytes.extend_from_slice(payload.to_string().as_bytes());
    Message::binary(bytes)
}

/// `rawPoint`: serve-sim streams the raw framebuffer, so rotated input maps back into it.
pub fn raw_point(platform: &str, screen: Option<Screen>, x: f32, y: f32) -> (f32, f32) {
    let Some(screen) = screen.filter(|s| platform == "ios" && s.width <= s.height) else {
        return (x, y);
    };
    match screen.orientation {
        Orientation::LandscapeLeft => (y, 1. - x),
        Orientation::LandscapeRight => (1. - y, x),
        Orientation::PortraitUpsideDown => (1. - x, 1. - y),
        Orientation::Portrait => (x, y),
    }
}

/// `hidUsageForCode`, from GPUI's key names.
pub fn hid_usage(key: &str) -> Option<u8> {
    let bytes = key.as_bytes();
    if bytes.len() == 1 {
        let c = bytes[0];
        return match c {
            b'a'..=b'z' => Some(0x04 + (c - b'a')),
            b'1'..=b'9' => Some(0x1e + (c - b'1')),
            b'0' => Some(0x27),
            b'-' => Some(0x2d),
            b'=' => Some(0x2e),
            b'[' => Some(0x2f),
            b']' => Some(0x30),
            b'\\' => Some(0x31),
            b';' => Some(0x33),
            b'\'' => Some(0x34),
            b'`' => Some(0x35),
            b',' => Some(0x36),
            b'.' => Some(0x37),
            b'/' => Some(0x38),
            _ => None,
        };
    }
    Some(match key {
        "enter" => 0x28,
        "escape" => 0x29,
        "backspace" => 0x2a,
        "tab" => 0x2b,
        "space" => 0x2c,
        "delete" => 0x4c,
        "right" => 0x4f,
        "left" => 0x50,
        "down" => 0x51,
        "up" => 0x52,
        _ => return None,
    })
}

/// `ANDROID_KEYCODE_BY_KEY`, from GPUI's key names.
fn android_keycode(key: &str) -> Option<u32> {
    Some(match key {
        "up" => 19,
        "down" => 20,
        "left" => 21,
        "right" => 22,
        "tab" => 61,
        "enter" => 66,
        "backspace" => 67,
        "delete" => 112,
        "home" => 122,
        "end" => 123,
        "pageup" => 92,
        "pagedown" => 93,
        _ => return None,
    })
}

/// `sendText`: serve-emu takes at most 300 UTF-8 bytes a packet and 64 packets.
pub fn android_text_chunks(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut chunk = String::new();
    for character in text.chars() {
        if chunk.len() + character.len_utf8() > ANDROID_MAX_TEXT_BYTES {
            chunks.push(std::mem::take(&mut chunk));
            if chunks.len() >= ANDROID_MAX_TEXT_CHUNKS {
                return chunks;
            }
        }
        chunk.push(character);
    }
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
    chunks
}

/// The packets one input becomes, or none while the device can't take it.
fn send_input(target: &Target, shared: &Arc<Mutex<Shared>>, out: &Outgoing, input: Input) {
    let avcc = target.avcc();
    let Ok(mut state) = shared.lock() else { return };
    if !state.admitted || (avcc && state.input_unavailable) {
        return;
    }
    let packets = packets(&target.platform, avcc, &mut state, input, Instant::now());
    for packet in packets {
        let _ = out.send(packet);
    }
}

fn packets(platform: &str, avcc: bool, state: &mut Shared, input: Input, now: Instant) -> Vec<Message> {
    let text = |value: Value| Message::text(value.to_string());
    match input {
        Input::Touch(phase, x, y) => {
            let name = match phase {
                Phase::Begin => "begin",
                Phase::Move => "move",
                Phase::End => "end",
            };
            if avcc {
                let (x, y) = raw_point(platform, state.screen, x, y);
                vec![tagged(IOS_MSG_TOUCH, json!({"type": name, "x": x, "y": y}))]
            } else {
                let action = match phase {
                    Phase::Begin => "down",
                    Phase::Move => "move",
                    Phase::End => "up",
                };
                vec![text(json!({"type": "touch", "action": action, "x": x, "y": y}))]
            }
        }
        Input::Key { key, text: typed, down } => {
            if avcc {
                return hid_usage(&key)
                    .map(|usage| {
                        tagged(IOS_MSG_KEY, json!({"type": if down { "down" } else { "up" }, "usage": usage}))
                    })
                    .into_iter()
                    .collect();
            }
            if !down {
                return Vec::new();
            }
            if key == "escape" {
                return vec![text(json!({"type": "back"}))];
            }
            if let Some(keycode) = android_keycode(&key) {
                return vec![text(json!({"type": "key", "keycode": keycode}))];
            }
            typed
                .filter(|typed| typed.chars().count() == 1)
                .map(|typed| text(json!({"type": "text", "text": typed})))
                .into_iter()
                .collect()
        }
        Input::Modifier { usage, down } if avcc => {
            vec![tagged(IOS_MSG_KEY, json!({"type": if down { "down" } else { "up" }, "usage": usage}))]
        }
        Input::Modifier { .. } => Vec::new(),
        Input::Text(pasted) if !avcc => android_text_chunks(&pasted)
            .into_iter()
            .map(|chunk| text(json!({"type": "text", "text": chunk})))
            .collect(),
        Input::Text(_) => Vec::new(),
        Input::Button(pressed) => {
            let double = pressed == Button::Home
                && state.last_home.is_some_and(|at| now.duration_since(at) < HOME_DOUBLE_TAP);
            state.last_home = (pressed == Button::Home && !double).then_some(now);
            if avcc {
                let name = match pressed {
                    Button::Home if double => Some("app_switcher"),
                    Button::Home => Some("home"),
                    Button::Recents => Some("app_switcher"),
                    Button::Back if platform == "android" => Some("back"),
                    Button::Back => None,
                };
                return name
                    .map(|name| tagged(IOS_MSG_BUTTON, json!({"button": name})))
                    .into_iter()
                    .collect();
            }
            let kind = match pressed {
                Button::Home if double => "recents",
                Button::Home => "home",
                Button::Back => "back",
                Button::Recents => "recents",
            };
            vec![text(json!({"type": kind}))]
        }
        Input::Rotate if platform == "ios" => {
            let current = state.screen.map_or(Orientation::Portrait, |s| s.orientation);
            vec![tagged(IOS_MSG_ORIENTATION, json!({"orientation": current.next().name()}))]
        }
        Input::Rotate | Input::Reconnect => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(message: &Message) -> (u8, Value) {
        let bytes = message.clone().into_data();
        (bytes[0], serde_json::from_slice(&bytes[1..]).unwrap())
    }

    fn admitted(screen: Option<Screen>) -> Shared {
        Shared {
            screen,
            admitted: true,
            ..Shared::default()
        }
    }

    #[test]
    fn ios_keys_go_out_as_hid_usages() {
        let mut state = admitted(None);
        let keys = [("/", 0x38), ("1", 0x1e), ("enter", 0x28), ("a", 0x04), ("0", 0x27)];
        for (key, usage) in keys {
            for down in [true, false] {
                let sent = packets("ios", true, &mut state, Input::Key { key: key.into(), text: None, down }, Instant::now());
                assert_eq!(
                    decode(&sent[0]),
                    (IOS_MSG_KEY, json!({"type": if down { "down" } else { "up" }, "usage": usage}))
                );
            }
        }
        assert!(packets("ios", true, &mut state, Input::Key { key: "f13".into(), text: None, down: true }, Instant::now()).is_empty());
    }

    #[test]
    fn rotated_ios_touches_map_into_the_raw_framebuffer() {
        let screen = |orientation| Some(Screen { width: 1170., height: 2532., orientation });
        assert_eq!(raw_point("ios", screen(Orientation::LandscapeLeft), 0.25, 0.5), (0.5, 0.75));
        assert_eq!(raw_point("ios", screen(Orientation::LandscapeRight), 0.25, 0.5), (0.5, 0.25));
        assert_eq!(raw_point("ios", screen(Orientation::PortraitUpsideDown), 0.25, 0.5), (0.75, 0.5));
        assert_eq!(raw_point("android", screen(Orientation::LandscapeLeft), 0.25, 0.5), (0.25, 0.5));
        let mut state = admitted(screen(Orientation::LandscapeLeft));
        let sent = packets("ios", true, &mut state, Input::Touch(Phase::Begin, 0.25, 0.5), Instant::now());
        assert_eq!(decode(&sent[0]), (IOS_MSG_TOUCH, json!({"type": "begin", "x": 0.5, "y": 0.75})));
        let sent = packets("android", false, &mut state, Input::Touch(Phase::End, 0.25, 0.5), Instant::now());
        assert_eq!(sent[0], Message::text(json!({"type": "touch", "action": "up", "x": 0.25, "y": 0.5}).to_string()));
    }

    #[test]
    fn a_second_home_press_soon_after_opens_the_app_switcher() {
        let mut state = admitted(None);
        let start = Instant::now();
        let first = packets("ios", true, &mut state, Input::Button(Button::Home), start);
        let second = packets("ios", true, &mut state, Input::Button(Button::Home), start + Duration::from_millis(200));
        let third = packets("ios", true, &mut state, Input::Button(Button::Home), start + Duration::from_millis(900));
        assert_eq!(decode(&first[0]).1, json!({"button": "home"}));
        assert_eq!(decode(&second[0]).1, json!({"button": "app_switcher"}));
        assert_eq!(decode(&third[0]).1, json!({"button": "home"}));
        let android = packets("android", false, &mut state, Input::Button(Button::Recents), start);
        assert_eq!(android[0], Message::text(json!({"type": "recents"}).to_string()));
    }

    #[test]
    fn android_keys_text_and_rotation_follow_serve_emu() {
        let mut state = admitted(None);
        let key = |key: &str, text: Option<&str>| Input::Key { key: key.into(), text: text.map(Into::into), down: true };
        let now = Instant::now();
        assert_eq!(packets("android", false, &mut state, key("escape", None), now)[0], Message::text(r#"{"type":"back"}"#));
        assert_eq!(packets("android", false, &mut state, key("enter", None), now)[0], Message::text(r#"{"type":"key","keycode":66}"#));
        assert_eq!(packets("android", false, &mut state, key("a", Some("A")), now)[0], Message::text(r#"{"type":"text","text":"A"}"#));
        assert!(packets("android", false, &mut state, Input::Rotate, now).is_empty());
        let long = "é".repeat(400);
        let chunks = android_text_chunks(&long);
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|c| c.len() <= 300));
        assert_eq!(chunks.concat(), long);
        let mut ios = admitted(Some(Screen { width: 1., height: 2., orientation: Orientation::LandscapeRight }));
        assert_eq!(decode(&packets("ios", true, &mut ios, Input::Rotate, now)[0]).1, json!({"orientation": "portrait"}));
    }

    #[test]
    fn screens_size_and_rotate_like_the_web() {
        assert!((aspect("ios", None) - 9. / 19.5).abs() < 1e-6);
        let landscape = Screen { width: 1170., height: 2532., orientation: Orientation::LandscapeLeft };
        assert!((aspect("ios", Some(landscape)) - 2532. / 1170.).abs() < 1e-4);
        assert_eq!(rotation("ios", Some(landscape)), 90);
        assert_eq!(rotation("android", Some(landscape)), 0);
        assert_eq!(fit_frame(0.5, 400., 300., 56.), (150., 300.));
        assert_eq!(fit_frame(2., 400., 300., 0.), (400., 200.));
        assert_eq!(fit_frame(1., 56., 300., 56.), (0., 0.));
        let (parsed, unavailable) = Screen::parse(&json!({"width": 10, "height": 20, "orientation": "portrait", "inputUnavailable": true})).unwrap();
        assert_eq!(parsed.orientation, Orientation::Portrait);
        assert!(unavailable);
        assert!(Screen::parse(&json!({"width": 0, "height": 20, "orientation": "portrait"})).is_none());
    }

    #[test]
    fn mjpeg_parts_split_on_their_markers() {
        let mut scanner = JpegScanner::default();
        let part = |n: u8| [vec![0xff, 0xd8, n, n], vec![0xff, 0xd9]].concat();
        let body = [b"--frame\r\nContent-Type: image/jpeg\r\n\r\n".to_vec(), part(1), b"\r\n--frame\r\n\r\n".to_vec(), part(2)].concat();
        let mut images = scanner.push(&body[..20]);
        images.extend(scanner.push(&body[20..body.len() - 1]));
        images.extend(scanner.push(&body[body.len() - 1..]));
        assert_eq!(images, [part(1), part(2)]);
    }

    #[test]
    fn screenshots_keep_only_the_png() {
        let mut png = vec![9, 9, 0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        png.extend_from_slice(&[0, 0, 0, 1, b'I', b'H', b'D', b'R', 7, 0, 0, 0, 0]);
        png.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 1, 2, 3, 4]);
        let mut noisy = png.clone();
        noisy.extend_from_slice(b"trailing");
        assert_eq!(extract_png(&noisy), Some(&png[2..]));
        assert_eq!(extract_png(&png[..png.len() - 2]), None);
    }

    /// A serve-sim stand-in: the AVCC feed carries one JPEG seed and stays open; the input
    /// socket admits the viewer, reports the screen, and hands back what the viewer sends.
    async fn fake_serve_sim(listener: tokio::net::TcpListener, received: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(10, 20, image::Rgb([200, 10, 10]))
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let mut head = [0u8; 512];
            let peeked = stream.peek(&mut head).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&head[..peeked]).to_string();
            let received = received.clone();
            let jpeg = jpeg.clone();
            tokio::spawn(async move {
                if request.contains("/helper/ws") {
                    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                    socket.send(Message::binary(vec![IOS_TAG_INPUT_ADMITTED])).await.unwrap();
                    let config = json!({"width": 1170, "height": 2532, "orientation": "portrait"});
                    socket.send(tagged(IOS_TAG_SCREEN_CONFIG, config)).await.unwrap();
                    while let Some(Ok(message)) = socket.next().await {
                        if let Message::Binary(bytes) = message {
                            let _ = received.send(bytes.to_vec());
                        }
                    }
                    return;
                }
                let mut buffer = vec![0u8; 2048];
                let _ = stream.read(&mut buffer).await;
                let mut body = b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\r\n".to_vec();
                if request.contains("stream.avcc") {
                    body.extend_from_slice(&((jpeg.len() + 1) as u32).to_be_bytes());
                    body.push(4);
                    body.extend_from_slice(&jpeg);
                } else {
                    body.extend_from_slice(b"--frame\r\n");
                }
                let _ = stream.write_all(&body).await;
                tokio::time::sleep(Duration::from_secs(30)).await;
            });
        }
    }

    #[test]
    fn an_ios_stream_shows_its_seed_and_sends_touches_once_admitted() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let (received, mut packets) = tokio::sync::mpsc::unbounded_channel();
            tokio::spawn(fake_serve_sim(listener, received));
            let access = Access::new(&origin, "ticket", "local");
            let target = Target {
                platform: "ios".into(),
                device_id: "phone".into(),
                host_id: "local".into(),
                serve_sim_only: false,
            };
            let (sink, woken) = Sink::new();
            let (events, news) = async_channel::unbounded();
            let (commands, inbox) = async_channel::unbounded();
            let session = tokio::spawn(async move {
                run(&access, &target, &sink, &events, &inbox).await;
                sink
            });
            let mut seen = Vec::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !(seen.contains(&Event::Status(Status::Streaming, None))
                && seen.iter().any(|e| matches!(e, Event::Screen(_)))
                && seen.contains(&Event::Input(true, None)))
            {
                let event = tokio::time::timeout_at(deadline, news.recv()).await.unwrap().unwrap();
                seen.push(event);
            }
            tokio::time::timeout_at(deadline, woken.recv()).await.unwrap().unwrap();
            commands.send(Input::Touch(Phase::Begin, 0.25, 0.5)).await.unwrap();
            let packet = tokio::time::timeout_at(deadline, packets.recv()).await.unwrap().unwrap();
            assert_eq!(packet[0], IOS_MSG_TOUCH);
            let touch: Value = serde_json::from_slice(&packet[1..]).unwrap();
            assert_eq!(touch, json!({"type": "begin", "x": 0.25, "y": 0.5}));
            drop(commands);
            let sink = tokio::time::timeout_at(deadline, session).await.unwrap().unwrap();
            let frame = sink.take().frame.unwrap_or_else(|| panic!("the seed frame, after {seen:?}"));
            assert_eq!((frame.width, frame.height), (10, 20));
        });
    }

    #[test]
    fn hub_urls_carry_the_ticket_and_host() {
        let access = Access::new("https://env.example/", "t k", "local");
        assert_eq!(
            access.http("/vendor/serve-sim", "/helper/a%20b/stream.avcc"),
            "https://env.example/api/device-hub/vendor/serve-sim/helper/a%20b/stream.avcc?wsTicket=t+k&hostId=local"
        );
        assert_eq!(
            access.ws("/vendor/serve-emu", "/ws?device=x&frame-meta=1"),
            "wss://env.example/api/device-hub/vendor/serve-emu/ws?device=x&frame-meta=1&wsTicket=t+k&hostId=local"
        );
        assert_eq!(device_query("a b/c"), "a%20b%2Fc");
    }
}
