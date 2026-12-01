//! Video through each platform's own media frameworks, so nothing large or GPL ships with the
//! app: AVFoundation and VideoToolbox on macOS, Media Foundation on Windows, and GStreamer on
//! Linux, loaded at run time so the app starts without it.
//!
//! Three jobs share one small surface: playing a file or URL ([`open`]), decoding a live H.264
//! feed ([`h264_decoder`], the Device panel), and encoding captured frames ([`encoder`], browser
//! recordings). Decoded frames land in a [`Sink`], which keeps only the latest and wakes its
//! owner once, however many arrive before it looks.

pub mod device_stream;
pub mod h264;
pub mod recording;

#[cfg(target_os = "macos")]
mod apple;
#[cfg(target_os = "linux")]
mod gst;
#[cfg(target_os = "windows")]
mod mf;

use gpui_kit::RenderImage;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// A CoreVideo frame, which GPUI's `surface` paints without a copy.
#[cfg(target_os = "macos")]
#[derive(Clone)]
pub struct PixelBuffer(pub objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>);

// CVPixelBuffers are reference counted by CoreFoundation, which is thread-safe.
#[cfg(target_os = "macos")]
unsafe impl Send for PixelBuffer {}
#[cfg(target_os = "macos")]
unsafe impl Sync for PixelBuffer {}

#[derive(Clone)]
pub enum Image {
    Bgra(Arc<RenderImage>),
    #[cfg(target_os = "macos")]
    Surface(PixelBuffer),
}

#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub image: Image,
}

impl Frame {
    /// Tightly packed BGRA rows as a frame GPUI paints.
    pub fn bgra(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let buffer = image::RgbaImage::from_raw(width, height, pixels)?;
        Some(Self {
            width,
            height,
            image: Image::Bgra(Arc::new(RenderImage::new([image::Frame::new(buffer)]))),
        })
    }
}

/// What a player or decoder reported since its owner last looked.
#[derive(Default)]
pub struct Update {
    pub frame: Option<Frame>,
    /// The player reached a point worth reading its position for (a seek or state change).
    pub moved: bool,
    pub ended: bool,
    pub error: Option<String>,
}

/// Where a backend's threads leave frames and news for the UI.
pub struct Sink {
    update: Mutex<Update>,
    wake: async_channel::Sender<()>,
}

impl Sink {
    /// A sink and the channel that wakes its owner; a wake means [`Sink::take`] has news.
    pub fn new() -> (Arc<Self>, async_channel::Receiver<()>) {
        let (wake, woken) = async_channel::bounded(1);
        (
            Arc::new(Self {
                update: Mutex::new(Update::default()),
                wake,
            }),
            woken,
        )
    }

    fn with(&self, change: impl FnOnce(&mut Update)) {
        if let Ok(mut update) = self.update.lock() {
            change(&mut update);
        }
        let _ = self.wake.try_send(());
    }

    pub fn frame(&self, frame: Frame) {
        self.with(|update| update.frame = Some(frame));
    }

    pub fn moved(&self) {
        self.with(|update| update.moved = true);
    }

    pub fn ended(&self) {
        self.with(|update| update.ended = true);
    }

    pub fn error(&self, message: String) {
        self.with(|update| {
            update.error.get_or_insert(message);
        });
    }

    pub fn take(&self) -> Update {
        self.update.lock().map(|mut update| std::mem::take(&mut *update)).unwrap_or_default()
    }
}

/// A file or URL playing: its own audio goes to the platform's output, in sync with the frames.
/// Made and driven on the UI thread, as AVFoundation requires.
pub trait Playback {
    fn play(&self);
    fn pause(&self);
    /// Seconds from the start; the frame there lands in the sink, paused or not.
    fn seek(&self, seconds: f64);
    fn set_volume(&self, volume: f64, muted: bool);
    /// Where playback stands, in seconds.
    fn position(&self) -> Option<f64>;
    /// The media's length, once known; read when the sink says playback `moved`.
    fn duration(&self) -> Option<f64>;
    /// The largest frame worth decoding, in device pixels; frames keep their aspect ratio.
    fn set_output_size(&self, _width: u32, _height: u32) {}
}

/// A live H.264 feed: Annex B access units in, frames out to the sink.
pub trait Decoder: Send {
    fn decode(&mut self, access_unit: &[u8], key: bool) -> Result<(), String>;
    /// Turns the frames clockwise by 0, 90, 180 or -90 degrees before they land.
    fn set_rotation(&mut self, _degrees: i32) {}
}

/// A recording: BGRA frames in, an MP4 (or WebM where no H.264 encoder exists) out.
pub trait Encoder: Send {
    /// `time` is seconds since the recording started; frames may come at any rate.
    fn push(&mut self, bgra: &[u8], width: u32, height: u32, time: f64) -> Result<(), String>;
    fn finish(self: Box<Self>) -> Result<(), String>;
}

/// A new recording's container: the MIME type MediaRecorder would report for it.
pub struct Recorder {
    pub encoder: Box<dyn Encoder>,
    pub mime_type: &'static str,
}

/// Why this machine plays no video, when it can't (GStreamer missing on Linux).
pub fn unavailable() -> Option<String> {
    #[cfg(target_os = "linux")]
    return gst::unavailable();
    #[cfg(not(target_os = "linux"))]
    None
}

/// Opens `url` (`https:`, `http:` or `file:`) paused, without blocking; its first frame and
/// length land in `sink`.
pub fn open(url: &str, sink: Arc<Sink>) -> Result<Box<dyn Playback>, String> {
    #[cfg(target_os = "linux")]
    return gst::open(url, sink);
    #[cfg(target_os = "macos")]
    return apple::open(url, sink);
    #[cfg(target_os = "windows")]
    return mf::open(url, sink);
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (url, sink);
        Err("Video playback isn't supported on this system.".into())
    }
}

/// A decoder for a live H.264 feed whose frames land in `sink`.
pub fn h264_decoder(sink: Arc<Sink>) -> Result<Box<dyn Decoder>, String> {
    #[cfg(target_os = "linux")]
    return gst::h264_decoder(sink);
    #[cfg(target_os = "macos")]
    return apple::h264_decoder(sink);
    #[cfg(target_os = "windows")]
    return mf::h264_decoder(sink);
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = sink;
        Err("H.264 decoding isn't supported on this system.".into())
    }
}

/// `createMediaRecorder`'s output: H.264 in MP4 at `bits_per_second`, written to `path` with the
/// extension the MIME type implies.
pub fn encoder(
    path: &Path,
    width: u32,
    height: u32,
    frame_rate: u32,
    bits_per_second: u32,
) -> Result<Recorder, String> {
    #[cfg(target_os = "linux")]
    return gst::encoder(path, width, height, frame_rate, bits_per_second);
    #[cfg(target_os = "macos")]
    return apple::encoder(path, width, height, frame_rate, bits_per_second);
    #[cfg(target_os = "windows")]
    return mf::encoder(path, width, height, frame_rate, bits_per_second);
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (path, width, height, frame_rate, bits_per_second);
        Err("Recording isn't supported on this system.".into())
    }
}

/// The largest size inside `max` with `natural`'s aspect ratio, never larger than `natural`.
pub fn fit(natural: (u32, u32), max: (u32, u32)) -> (u32, u32) {
    let (width, height) = (natural.0.max(1) as f64, natural.1.max(1) as f64);
    let scale = (max.0 as f64 / width).min(max.1 as f64 / height).min(1.);
    (((width * scale).round() as u32).max(2), ((height * scale).round() as u32).max(2))
}

#[cfg(test)]
mod tests {
    use super::{Frame, Image, Sink, fit};

    #[test]
    fn sinks_keep_the_latest_frame_and_wake_once() {
        let (sink, woken) = Sink::new();
        sink.frame(Frame::bgra(1, 1, vec![1, 2, 3, 255]).unwrap());
        sink.frame(Frame::bgra(2, 1, vec![0; 8]).unwrap());
        sink.moved();
        assert_eq!(woken.len(), 1);
        let update = sink.take();
        let frame = update.frame.unwrap();
        assert_eq!((frame.width, frame.height), (2, 1));
        assert!(matches!(frame.image, Image::Bgra(_)));
        assert!(update.moved);
        assert!(sink.take().frame.is_none());
        assert!(Frame::bgra(2, 2, vec![0; 4]).is_none());
    }

    #[test]
    fn frames_fit_their_box_without_growing() {
        assert_eq!(fit((1920, 1080), (960, 960)), (960, 540));
        assert_eq!(fit((320, 240), (1920, 1080)), (320, 240));
        assert_eq!(fit((1080, 1920), (500, 500)), (281, 500));
    }
}
