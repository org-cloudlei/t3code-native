//! Windows: Media Foundation. Playback reads BGRA frames with an `IMFSourceReader` and paces
//! them against the sound, which a second reader decodes to float PCM for rodio; the Device
//! panel's H.264 goes through Microsoft's H.264 decoder MFT (NV12, converted to BGRA here); and
//! recordings are written by an `IMFSinkWriter` as H.264 in MP4.

use super::{Decoder, Encoder, Frame, Playback, Recorder, Sink};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Variant::{VT_I8, VT_UI8};
use windows::core::{GUID, HSTRING};

/// Each Media Foundation thread joins the multithreaded apartment and starts MF once.
fn startup() -> Result<(), String> {
    // SAFETY: COM and MF initialization for this thread; repeated calls only add references.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.message())
    }
}

fn media_type(major: &GUID, subtype: &GUID) -> windows::core::Result<IMFMediaType> {
    // SAFETY: a new media type with its two required attributes.
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        Ok(kind)
    }
}

fn frame_size(kind: &IMFMediaType) -> Option<(u32, u32)> {
    // SAFETY: MF_MT_FRAME_SIZE packs width and height into one UINT64.
    let packed = unsafe { kind.GetUINT64(&MF_MT_FRAME_SIZE) }.ok()?;
    Some(((packed >> 32) as u32, packed as u32))
}

fn variant_i64(value: i64) -> PROPVARIANT {
    let mut variant = PROPVARIANT::default();
    // SAFETY: a VT_I8 PROPVARIANT carries its value in `hVal`.
    unsafe {
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_I8;
        inner.Anonymous.hVal = value;
    }
    variant
}

/// A sample's bytes, copied out of its contiguous buffer.
fn sample_bytes(sample: &IMFSample) -> Option<Vec<u8>> {
    // SAFETY: the buffer is locked only while its bytes are copied.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer().ok()?;
        let mut data = std::ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&mut data, None, Some(&mut length)).ok()?;
        let bytes = std::slice::from_raw_parts(data, length as usize).to_vec();
        let _ = buffer.Unlock();
        Some(bytes)
    }
}

/// BGRA rows from RGB32, which MF lays out bottom-up when its stride is negative.
fn bgra_frame(bytes: &[u8], width: u32, height: u32, stride: i32) -> Option<Frame> {
    let row = width as usize * 4;
    let pitch = (stride.unsigned_abs() as usize).max(row);
    let mut pixels = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        let source = if stride < 0 { height as usize - 1 - y } else { y };
        let start = source * pitch;
        pixels.extend_from_slice(bytes.get(start..start + row)?);
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    Frame::bgra(width, height, pixels)
}

enum Command {
    Play,
    Pause,
    Seek(f64),
    Volume(f32, bool),
}

/// What the reader thread shares with the UI.
#[derive(Default)]
struct Shared {
    position: f64,
    duration: Option<f64>,
}

struct Player {
    commands: Sender<Command>,
    shared: Arc<Mutex<Shared>>,
}

pub fn open(url: &str, sink: Arc<Sink>) -> Result<Box<dyn Playback>, String> {
    let (commands, inbox) = std::sync::mpsc::channel();
    let shared = Arc::new(Mutex::new(Shared::default()));
    let (thread_shared, url) = (shared.clone(), url.to_owned());
    std::thread::Builder::new()
        .name("video-player".into())
        .spawn(move || {
            if let Err(error) = play(&url, &sink, &thread_shared, inbox) {
                sink.error(error);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Box::new(Player { commands, shared }))
}

impl Playback for Player {
    fn play(&self) {
        let _ = self.commands.send(Command::Play);
    }

    fn pause(&self) {
        let _ = self.commands.send(Command::Pause);
    }

    fn seek(&self, seconds: f64) {
        let _ = self.commands.send(Command::Seek(seconds));
    }

    fn set_volume(&self, volume: f64, muted: bool) {
        let _ = self.commands.send(Command::Volume(volume as f32, muted));
    }

    fn position(&self) -> Option<f64> {
        self.shared.lock().ok().map(|shared| shared.position)
    }

    fn duration(&self) -> Option<f64> {
        self.shared.lock().ok().and_then(|shared| shared.duration)
    }
}

fn reader(url: &str, video: bool) -> windows::core::Result<IMFSourceReader> {
    // SAFETY: a source reader for `url`; video readers convert to RGB32 themselves.
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
        if video {
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        }
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(url), &attributes)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        let stream = if video { MF_SOURCE_READER_FIRST_VIDEO_STREAM } else { MF_SOURCE_READER_FIRST_AUDIO_STREAM };
        reader.SetStreamSelection(stream.0 as u32, true)?;
        let output = if video {
            media_type(&MFMediaType_Video, &MFVideoFormat_RGB32)?
        } else {
            media_type(&MFMediaType_Audio, &MFAudioFormat_Float)?
        };
        reader.SetCurrentMediaType(stream.0 as u32, None, &output)?;
        Ok(reader)
    }
}

/// The sound: decoded ahead into a bounded queue that rodio drains at its own pace, which is
/// the clock the frames follow.
struct Sound {
    player: rodio::Player,
    _device: rodio::MixerDeviceSink,
    played: Arc<AtomicU64>,
    rate: u32,
    channels: u16,
    feed: Option<SyncSender<Vec<f32>>>,
    reader: IMFSourceReader,
}

struct Queue {
    samples: Receiver<Vec<f32>>,
    current: Vec<f32>,
    at: usize,
    played: Arc<AtomicU64>,
    rate: u32,
    channels: u16,
}

impl Iterator for Queue {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.at >= self.current.len() {
            self.current = self.samples.try_recv().unwrap_or_else(|_| vec![0.; self.channels as usize]);
            self.at = 0;
        }
        let sample = self.current.get(self.at).copied().unwrap_or(0.);
        self.at += 1;
        self.played.fetch_add(1, Ordering::Relaxed);
        Some(sample)
    }
}

impl rodio::Source for Queue {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        rodio::ChannelCount::new(self.channels).unwrap_or(rodio::ChannelCount::MIN)
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        rodio::SampleRate::new(self.rate).unwrap_or(rodio::SampleRate::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

impl Sound {
    fn open(url: &str) -> Option<Self> {
        let reader = reader(url, false).ok()?;
        // SAFETY: the reader's negotiated float output.
        let (rate, channels) = unsafe {
            let kind = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32).ok()?;
            (
                kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).ok()?,
                kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).ok()? as u16,
            )
        };
        let mut device = rodio::DeviceSinkBuilder::open_default_sink().ok()?;
        device.log_on_drop(false);
        let player = rodio::Player::connect_new(device.mixer());
        player.pause();
        Some(Self {
            player,
            _device: device,
            played: Arc::new(AtomicU64::new(0)),
            rate,
            channels,
            feed: None,
            reader,
        })
    }

    /// Starts the queue again at `seconds`, as after a seek.
    fn restart(&mut self, seconds: f64) {
        self.player.clear();
        // SAFETY: seeking the audio reader in 100ns units.
        let _ = unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &variant_i64((seconds * 1e7) as i64)) };
        self.played.store((seconds * self.rate as f64 * self.channels as f64) as u64, Ordering::Relaxed);
        let (feed, samples) = std::sync::mpsc::sync_channel(32);
        self.player.append(Queue {
            samples,
            current: Vec::new(),
            at: 0,
            played: self.played.clone(),
            rate: self.rate,
            channels: self.channels,
        });
        self.feed = Some(feed);
    }

    /// Decodes until the queue is full.
    fn fill(&mut self) {
        let Some(feed) = &self.feed else { return };
        loop {
            let mut flags = 0;
            let mut sample = None;
            // SAFETY: a synchronous read from the audio stream.
            let read = unsafe {
                self.reader.ReadSample(
                    MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )
            };
            if read.is_err() || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return;
            }
            let Some(bytes) = sample.as_ref().and_then(sample_bytes) else { continue };
            let floats: Vec<f32> = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            match feed.try_send(floats) {
                Ok(()) => {}
                Err(_) => return,
            }
        }
    }

    fn seconds(&self) -> f64 {
        self.played.load(Ordering::Relaxed) as f64 / (self.rate as f64 * self.channels.max(1) as f64)
    }
}

/// The reader thread: one frame read ahead, shown when the clock reaches it.
fn play(url: &str, sink: &Arc<Sink>, shared: &Arc<Mutex<Shared>>, commands: Receiver<Command>) -> Result<(), String> {
    startup()?;
    let video = reader(url, true).map_err(|e| e.message())?;
    // SAFETY: the negotiated RGB32 output and the source's length in 100ns units.
    let (size, stride, duration) = unsafe {
        let kind = video
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|e| e.message())?;
        let size = frame_size(&kind).ok_or("The video has no frame size.")?;
        let stride = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(size.0 as i32 * 4);
        let duration = video
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()
            .filter(|v| v.Anonymous.Anonymous.vt == VT_UI8)
            .map(|v| v.Anonymous.Anonymous.Anonymous.uhVal as f64 / 1e7);
        (size, stride, duration)
    };
    if let Ok(mut shared) = shared.lock() {
        shared.duration = duration;
    }
    sink.moved();
    let mut sound = Sound::open(url);
    if let Some(sound) = sound.as_mut() {
        sound.restart(0.);
    }
    let read = |into: &mut Option<(f64, Frame)>| -> bool {
        let mut flags = 0;
        let mut stamp = 0i64;
        let mut sample = None;
        // SAFETY: a synchronous read from the video stream.
        let result = unsafe {
            video.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                Some(&mut flags),
                Some(&mut stamp),
                Some(&mut sample),
            )
        };
        if result.is_err() || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return false;
        }
        *into = sample
            .as_ref()
            .and_then(sample_bytes)
            .and_then(|bytes| bgra_frame(&bytes, size.0, size.1, stride))
            .map(|frame| (stamp as f64 / 1e7, frame));
        true
    };
    let mut next = None;
    let mut more = read(&mut next);
    if let Some((_, frame)) = next.take() {
        sink.frame(frame);
    }
    let mut playing = false;
    let mut started = (Instant::now(), 0.);
    let mut volume = (1., false);
    loop {
        let clock = |started: (Instant, f64), sound: &Option<Sound>| match sound {
            Some(sound) => sound.seconds(),
            None => started.1 + started.0.elapsed().as_secs_f64(),
        };
        let wait = if !playing {
            None
        } else {
            if next.is_none() && more {
                more = read(&mut next);
            }
            match &next {
                None => {
                    playing = false;
                    if let Some(sound) = &sound {
                        sound.player.pause();
                    }
                    sink.ended();
                    continue;
                }
                Some((at, _)) => Some((*at - clock(started, &sound)).max(0.)),
            }
        };
        if let Some(sound) = sound.as_mut().filter(|_| playing) {
            sound.fill();
        }
        let command = match wait {
            None => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(seconds) => commands.recv_timeout(Duration::from_secs_f64(seconds.min(0.25))),
        };
        match command {
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {
                let now = clock(started, &sound);
                if let Some((at, frame)) = next.take_if(|(at, _)| *at <= now + 0.005) {
                    if let Ok(mut shared) = shared.lock() {
                        shared.position = at;
                    }
                    sink.frame(frame);
                }
            }
            Ok(Command::Play) => {
                let position = shared.lock().map(|s| s.position).unwrap_or(0.);
                started = (Instant::now(), position);
                playing = true;
                if let Some(sound) = &sound {
                    sound.player.play();
                }
            }
            Ok(Command::Pause) => {
                playing = false;
                if let Some(sound) = &sound {
                    sound.player.pause();
                }
            }
            Ok(Command::Seek(seconds)) => {
                // SAFETY: seeking the video reader in 100ns units.
                let _ = unsafe { video.SetCurrentPosition(&GUID::zeroed(), &variant_i64((seconds * 1e7) as i64)) };
                if let Some(sound) = sound.as_mut() {
                    sound.restart(seconds);
                    sound.player.set_volume(if volume.1 { 0. } else { volume.0 });
                    if playing {
                        sound.player.play();
                    }
                }
                started = (Instant::now(), seconds);
                next = None;
                more = read(&mut next);
                if let Some((at, frame)) = next.take() {
                    if let Ok(mut shared) = shared.lock() {
                        shared.position = at.max(seconds);
                    }
                    sink.frame(frame);
                }
                sink.moved();
            }
            Ok(Command::Volume(level, muted)) => {
                volume = (level, muted);
                if let Some(sound) = &sound {
                    sound.player.set_volume(if muted { 0. } else { level });
                }
            }
        }
    }
}

/// NV12 (a Y plane, then interleaved Cb and Cr) to BGRA, full-range BT.601 as the decoder
/// reports for screen video.
pub fn nv12_to_bgra(nv12: &[u8], width: u32, height: u32, pitch: usize) -> Option<Vec<u8>> {
    let (width, height) = (width as usize, height as usize);
    let chroma = pitch * height;
    let mut out = vec![0; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let luma = *nv12.get(y * pitch + x)? as f32;
            let at = chroma + (y / 2) * pitch + (x & !1);
            let cb = *nv12.get(at)? as f32 - 128.;
            let cr = *nv12.get(at + 1)? as f32 - 128.;
            let pixel = &mut out[(y * width + x) * 4..][..4];
            pixel[0] = (luma + 1.772 * cb).clamp(0., 255.) as u8;
            pixel[1] = (luma - 0.344_136 * cb - 0.714_136 * cr).clamp(0., 255.) as u8;
            pixel[2] = (luma + 1.402 * cr).clamp(0., 255.) as u8;
            pixel[3] = 255;
        }
    }
    Some(out)
}

struct LiveDecoder {
    transform: IMFTransform,
    sink: Arc<Sink>,
    size: Option<(u32, u32, usize)>,
    /// Clockwise degrees each frame turns before it lands.
    rotation: i32,
}

// Media Foundation transforms are free-threaded; the decoder is driven from one task.
unsafe impl Send for LiveDecoder {}

pub fn h264_decoder(sink: Arc<Sink>) -> Result<Box<dyn Decoder>, String> {
    startup()?;
    // SAFETY: Microsoft's H.264 decoder MFT with H.264 in and NV12 out.
    unsafe {
        let transform: IMFTransform =
            CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        let input = media_type(&MFMediaType_Video, &MFVideoFormat_H264).map_err(|e| e.message())?;
        transform.SetInputType(0, &input, 0).map_err(|e| e.message())?;
        let mut decoder = LiveDecoder { transform, sink, size: None, rotation: 0 };
        decoder.choose_output().map_err(|e| e.message())?;
        Ok(Box::new(decoder))
    }
}

impl LiveDecoder {
    /// The first NV12 output the decoder offers, and the frame size it carries.
    fn choose_output(&mut self) -> windows::core::Result<()> {
        // SAFETY: the decoder's own output types, enumerated until NV12.
        unsafe {
            for index in 0.. {
                let kind = self.transform.GetOutputAvailableType(0, index)?;
                if kind.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    self.transform.SetOutputType(0, &kind, 0)?;
                    self.size = frame_size(&kind).map(|(w, h)| {
                        let pitch = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as usize).unwrap_or(w as usize);
                        (w, h, pitch)
                    });
                    return Ok(());
                }
            }
        }
        Err(windows::core::Error::empty())
    }

    fn drain(&mut self) -> Result<(), String> {
        loop {
            // SAFETY: the decoder provides its own output samples (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES).
            let mut output = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            let result = unsafe { self.transform.ProcessOutput(0, &mut output, &mut status) };
            let sample = std::mem::ManuallyDrop::into_inner(std::mem::take(&mut output[0].pSample));
            match result {
                Ok(()) => {
                    let (Some(sample), Some((width, height, pitch))) = (sample, self.size) else { continue };
                    let bytes = sample_bytes(&sample).ok_or("The decoder returned no frame.")?;
                    let rotation = self.rotation;
                    if let Some(frame) = nv12_to_bgra(&bytes, width, height, pitch).and_then(|pixels| {
                        let (pixels, width, height) = super::rotate_bgra(pixels, width, height, rotation);
                        Frame::bgra(width, height, pixels)
                    }) {
                        self.sink.frame(frame);
                    }
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.choose_output().map_err(|e| e.message())?;
                }
                Err(error) => return Err(error.message()),
            }
        }
    }
}

impl Decoder for LiveDecoder {
    fn set_rotation(&mut self, degrees: i32) {
        self.rotation = degrees;
    }

    fn decode(&mut self, access_unit: &[u8], _key: bool) -> Result<(), String> {
        // SAFETY: a memory buffer holding the access unit, wrapped in a sample for the decoder.
        unsafe {
            let buffer = MFCreateMemoryBuffer(access_unit.len() as u32).map_err(|e| e.message())?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None).map_err(|e| e.message())?;
            std::ptr::copy_nonoverlapping(access_unit.as_ptr(), data, access_unit.len());
            let _ = buffer.Unlock();
            buffer.SetCurrentLength(access_unit.len() as u32).map_err(|e| e.message())?;
            let sample = MFCreateSample().map_err(|e| e.message())?;
            sample.AddBuffer(&buffer).map_err(|e| e.message())?;
            self.transform.ProcessInput(0, &sample, 0).map_err(|e| e.message())?;
        }
        self.drain()
    }
}

struct FileEncoder {
    writer: IMFSinkWriter,
    stream: u32,
    size: (u32, u32),
}

// The sink writer is driven from the recording's one thread.
unsafe impl Send for FileEncoder {}

pub fn encoder(
    path: &Path,
    width: u32,
    height: u32,
    frame_rate: u32,
    bits_per_second: u32,
) -> Result<Recorder, String> {
    startup()?;
    let (width, height) = (width.max(2) & !1, height.max(2) & !1);
    let pack = |high: u32, low: u32| ((high as u64) << 32) | low as u64;
    // SAFETY: a sink writer to an `.mp4` path: H.264 out, RGB32 in.
    let built = unsafe {
        (|| -> windows::core::Result<(IMFSinkWriter, u32)> {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
            attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attributes)?;
            let output = media_type(&MFMediaType_Video, &MFVideoFormat_H264)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bits_per_second)?;
            output.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            output.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            output.SetUINT64(&MF_MT_FRAME_RATE, pack(frame_rate.max(1), 1))?;
            output.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            let stream = writer.AddStream(&output)?;
            let input = media_type(&MFMediaType_Video, &MFVideoFormat_RGB32)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            input.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            input.SetUINT64(&MF_MT_FRAME_RATE, pack(frame_rate.max(1), 1))?;
            input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, width * 4)?;
            writer.SetInputMediaType(stream, &input, None)?;
            writer.BeginWriting()?;
            Ok((writer, stream))
        })()
    };
    let (writer, stream) = built.map_err(|e| e.message())?;
    Ok(Recorder {
        encoder: Box::new(FileEncoder {
            writer,
            stream,
            size: (width, height),
        }),
        mime_type: "video/mp4;codecs=avc1",
    })
}

impl Encoder for FileEncoder {
    fn push(&mut self, bgra: &[u8], width: u32, height: u32, time: f64) -> Result<(), String> {
        let (out_width, out_height) = self.size;
        let row = out_width as usize * 4;
        let length = row * out_height as usize;
        // SAFETY: a memory buffer of the stream's frame size, filled row by row, then written.
        unsafe {
            let buffer = MFCreateMemoryBuffer(length as u32).map_err(|e| e.message())?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None).map_err(|e| e.message())?;
            std::ptr::write_bytes(data, 0, length);
            let copy = (out_width.min(width) as usize) * 4;
            for y in 0..out_height.min(height) as usize {
                if let Some(source) = bgra.get(y * width as usize * 4..y * width as usize * 4 + copy) {
                    std::ptr::copy_nonoverlapping(source.as_ptr(), data.add(y * row), copy);
                }
            }
            let _ = buffer.Unlock();
            buffer.SetCurrentLength(length as u32).map_err(|e| e.message())?;
            let sample = MFCreateSample().map_err(|e| e.message())?;
            sample.AddBuffer(&buffer).map_err(|e| e.message())?;
            sample.SetSampleTime((time.max(0.) * 1e7) as i64).map_err(|e| e.message())?;
            self.writer.WriteSample(self.stream, &sample).map_err(|e| e.message())?;
        }
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
        // SAFETY: finalizing writes the MP4's index and closes the file.
        unsafe { self.writer.Finalize() }.map_err(|e| e.message())
    }
}

#[cfg(test)]
mod tests {
    use super::nv12_to_bgra;

    #[test]
    fn nv12_converts_to_bgra() {
        // A 2x2 frame: white luma, neutral chroma.
        let nv12 = [235, 235, 235, 235, 128, 128];
        let bgra = nv12_to_bgra(&nv12, 2, 2, 2).unwrap();
        assert_eq!(&bgra[..4], &[235, 235, 235, 255]);
    }
}
