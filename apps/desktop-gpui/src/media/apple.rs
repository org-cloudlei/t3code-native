//! macOS: AVPlayer with an `AVPlayerItemVideoOutput` for playback (AVPlayer plays the sound),
//! VideoToolbox for the Device panel's H.264, and AVAssetWriter for recordings. Frames stay
//! CoreVideo buffers in the 420f layout GPUI's `surface` paints.

use super::h264;
use super::{Decoder, Encoder, Frame, Image, PixelBuffer, Playback, Recorder, Sink};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker, Message};
use objc2_av_foundation::{
    AVAssetWriter, AVAsynchronousKeyValueLoading, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVAssetWriterStatus,
    AVFileTypeMPEG4, AVMediaTypeVideo, AVPlayer, AVPlayerItem, AVPlayerItemVideoOutput,
    AVURLAsset, AVVideoAverageBitRateKey, AVVideoCodecKey, AVVideoCodecTypeH264,
    AVVideoCompressionPropertiesKey, AVVideoHeightKey, AVVideoWidthKey,
};
use objc2_core_foundation::{CFDictionary, CFRetained, CFString};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMTimeInvalid, kCMTimeZero,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferGetWidthOfPlane, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferPool, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVReturnSuccess,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use objc2_video_toolbox::{VTDecodeFrameFlags, VTDecompressionOutputCallbackRecord, VTDecompressionSession};
use std::ffi::c_void;
use std::path::Path;
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

/// `{ kCVPixelBufferPixelFormatTypeKey: format }`, as Foundation and CoreFoundation both read it.
fn pixel_format(format: u32) -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: CFString and NSString are toll-free bridged.
    let key: &NSString = unsafe { &*(kCVPixelBufferPixelFormatTypeKey as *const CFString as *const NSString) };
    let value = NSNumber::new_u32(format);
    let value: &AnyObject = &value;
    NSDictionary::from_slices(&[key], &[value])
}

fn object<T: Message>(value: Retained<T>) -> Retained<AnyObject> {
    // SAFETY: every Objective-C object is an `AnyObject`.
    unsafe { Retained::cast_unchecked(value) }
}

fn as_cf(dictionary: &NSDictionary<NSString, AnyObject>) -> &CFDictionary {
    // SAFETY: NSDictionary and CFDictionary are toll-free bridged.
    unsafe { &*(dictionary as *const NSDictionary<NSString, AnyObject> as *const CFDictionary) }
}

fn surface_frame(buffer: Retained<CVPixelBuffer>) -> Frame {
    // SAFETY: `Retained` and `CFRetained` hold the same +1 reference to a CoreFoundation object.
    let buffer: CFRetained<CVPixelBuffer> =
        unsafe { CFRetained::from_raw(NonNull::new_unchecked(Retained::into_raw(buffer))) };
    cf_surface_frame(buffer)
}

fn cf_surface_frame(buffer: CFRetained<CVPixelBuffer>) -> Frame {
    let width = CVPixelBufferGetWidth(&buffer) as u32;
    let height = CVPixelBufferGetHeight(&buffer) as u32;
    Frame {
        width,
        height,
        image: Image::Surface(PixelBuffer(buffer)),
    }
}

struct Player {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    observer: Retained<AnyObject>,
}

pub fn open(url: &str, sink: Arc<Sink>) -> Result<Box<dyn Playback>, String> {
    let mtm = MainThreadMarker::new().ok_or("Videos open on the main thread.")?;
    let url = NSURL::URLWithString(&NSString::from_str(url)).ok_or("Invalid video address.")?;
    // SAFETY: AVFoundation's documented constructors, called on the main thread.
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
        let attributes = pixel_format(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
        let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
            AVPlayerItemVideoOutput::alloc(),
            Some(&attributes),
        );
        item.addOutput(&output);
        let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
        let loaded = sink.clone();
        let load_item = item.clone();
        let keys = objc2_foundation::NSArray::from_retained_slice(&[NSString::from_str("playable")]);
        let on_loaded = RcBlock::new(move || {
            if load_item.asset().isPlayable() {
                loaded.moved();
            } else {
                let message = load_item.error().map(|e| e.localizedDescription().to_string());
                loaded.error(message.unwrap_or_else(|| "Playback failed.".into()));
            }
        });
        asset.loadValuesAsynchronouslyForKeys_completionHandler(&keys, Some(&on_loaded));
        // Called while playing, and when time jumps (seeks): the newest frame, if there is one.
        let frames = sink.clone();
        let watched = player.clone();
        let tick = RcBlock::new(move |time: CMTime| {
            if output.hasNewPixelBufferForItemTime(time)
                && let Some(buffer) = output.copyPixelBufferForItemTime_itemTimeForDisplay(time, null_mut())
            {
                frames.frame(surface_frame(buffer));
            }
            if watched.rate() == 0. {
                let length = watched.currentItem().map(|item| item.duration().seconds());
                if length.is_some_and(|length| length.is_finite() && time.seconds() >= length - 0.05) {
                    frames.ended();
                } else {
                    frames.moved();
                }
            }
        });
        let observer = player.addPeriodicTimeObserverForInterval_queue_usingBlock(
            CMTime::with_seconds(1. / 60., 600),
            None,
            &tick,
        );
        player.seekToTime_toleranceBefore_toleranceAfter(kCMTimeZero, kCMTimeZero, kCMTimeZero);
        Ok(Box::new(Player { player, item, observer }))
    }
}

impl Playback for Player {
    fn play(&self) {
        // SAFETY: (all below) AVPlayer's own methods on the main thread that made it.
        unsafe { self.player.play() };
    }

    fn pause(&self) {
        unsafe { self.player.pause() };
    }

    fn seek(&self, seconds: f64) {
        unsafe {
            self.player.seekToTime_toleranceBefore_toleranceAfter(
                CMTime::with_seconds(seconds.max(0.), 600),
                kCMTimeZero,
                kCMTimeZero,
            );
        }
    }

    fn set_volume(&self, volume: f64, muted: bool) {
        unsafe {
            self.player.setVolume(volume.clamp(0., 1.) as f32);
            self.player.setMuted(muted);
        }
    }

    fn position(&self) -> Option<f64> {
        let seconds = unsafe { self.player.currentTime().seconds() };
        seconds.is_finite().then_some(seconds.max(0.))
    }

    fn duration(&self) -> Option<f64> {
        let seconds = unsafe { self.item.duration().seconds() };
        (seconds.is_finite() && seconds > 0.).then_some(seconds)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            self.player.pause();
            self.player.removeTimeObserver(&self.observer);
        }
    }
}

/// Where a live decoder's frames go: the sink, after the turn the stream asked for.
struct Output {
    sink: Arc<Sink>,
    rotation: AtomicI32,
    /// IOSurface-backed 420f buffers at the turned size, as GPUI's `surface` paints them.
    pool: Mutex<Option<((usize, usize), CFRetained<CVPixelBufferPool>)>>,
}

fn rotation_pool(width: usize, height: usize) -> Option<CFRetained<CVPixelBufferPool>> {
    // SAFETY: CFString and NSString are toll-free bridged; the pool is returned at +1.
    unsafe {
        let key = |key: &CFString| &*(key as *const CFString as *const NSString);
        let number = |value: usize| object(NSNumber::new_usize(value));
        let surface: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
        let attributes = NSDictionary::from_retained_objects(
            &[
                key(kCVPixelBufferPixelFormatTypeKey),
                key(kCVPixelBufferWidthKey),
                key(kCVPixelBufferHeightKey),
                key(kCVPixelBufferIOSurfacePropertiesKey),
            ],
            &[
                object(NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)),
                number(width),
                number(height),
                object(surface),
            ],
        );
        let mut pool: *mut CVPixelBufferPool = null_mut();
        let status = CVPixelBufferPool::create(None, None, Some(as_cf(&attributes)), NonNull::from(&mut pool));
        NonNull::new(pool).filter(|_| status == kCVReturnSuccess).map(|pool| CFRetained::from_raw(pool))
    }
}

impl Output {
    /// `source` turned clockwise by `degrees` into a pooled buffer, plane by plane.
    fn rotate(&self, source: &CVPixelBuffer, degrees: i32) -> Option<CFRetained<CVPixelBuffer>> {
        if CVPixelBufferGetPixelFormatType(source) != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange {
            return None;
        }
        let size = super::rotated_size(CVPixelBufferGetWidth(source), CVPixelBufferGetHeight(source), degrees);
        let mut pool = self.pool.lock().ok()?;
        if pool.as_ref().is_none_or(|(made, _)| *made != size) {
            *pool = Some((size, rotation_pool(size.0, size.1)?));
        }
        let (_, pool) = pool.as_ref()?;
        let mut buffer: *mut CVPixelBuffer = null_mut();
        // SAFETY: a buffer from the pool, returned at +1; both buffers are locked while their
        // planes are read and written, and each plane is addressed within its rows.
        unsafe {
            if CVPixelBufferPool::create_pixel_buffer(None, pool, NonNull::from(&mut buffer)) != kCVReturnSuccess {
                return None;
            }
            let target = CFRetained::from_raw(NonNull::new(buffer)?);
            CVPixelBufferLockBaseAddress(source, CVPixelBufferLockFlags::ReadOnly);
            CVPixelBufferLockBaseAddress(&target, CVPixelBufferLockFlags(0));
            for (plane, bpp) in [(0, 1), (1, 2)] {
                let (width, height) = (CVPixelBufferGetWidthOfPlane(source, plane), CVPixelBufferGetHeightOfPlane(source, plane));
                let turned = (CVPixelBufferGetWidthOfPlane(&target, plane), CVPixelBufferGetHeightOfPlane(&target, plane));
                let from = CVPixelBufferGetBaseAddressOfPlane(source, plane) as *const u8;
                let to = CVPixelBufferGetBaseAddressOfPlane(&target, plane) as *mut u8;
                if from.is_null() || to.is_null() || super::rotated_size(width, height, degrees) != turned {
                    continue;
                }
                let (from_stride, to_stride) =
                    (CVPixelBufferGetBytesPerRowOfPlane(source, plane), CVPixelBufferGetBytesPerRowOfPlane(&target, plane));
                let from = std::slice::from_raw_parts(from, from_stride * height);
                let to = std::slice::from_raw_parts_mut(to, to_stride * turned.1);
                super::rotate_plane(from, from_stride, width, height, bpp, to, to_stride, degrees);
            }
            CVPixelBufferUnlockBaseAddress(&target, CVPixelBufferLockFlags(0));
            CVPixelBufferUnlockBaseAddress(source, CVPixelBufferLockFlags::ReadOnly);
            Some(target)
        }
    }
}

/// VideoToolbox's output: each decoded buffer to the output the session was made with.
unsafe extern "C-unwind" fn decoded(
    output: *mut c_void,
    _frame: *mut c_void,
    status: i32,
    _flags: objc2_video_toolbox::VTDecodeInfoFlags,
    buffer: *mut CVImageBuffer,
    _pts: CMTime,
    _duration: CMTime,
) {
    // SAFETY: `output` is the `Arc<Output>` the decoder holds for the session's whole life.
    let output = unsafe { &*(output as *const Output) };
    if status != 0 {
        output.sink.error(format!("VideoToolbox error {status}"));
        return;
    }
    let Some(buffer) = NonNull::new(buffer) else { return };
    // SAFETY: the callback borrows the buffer; retaining it keeps it past the callback.
    let buffer = unsafe { Retained::retain(buffer.as_ptr() as *mut CVPixelBuffer) };
    let Some(buffer) = buffer else { return };
    let degrees = output.rotation.load(Ordering::Relaxed);
    match (degrees != 0).then(|| output.rotate(&buffer, degrees)).flatten() {
        Some(turned) => output.sink.frame(cf_surface_frame(turned)),
        None => output.sink.frame(surface_frame(buffer)),
    }
}

struct LiveDecoder {
    output: Arc<Output>,
    session: Option<CFRetained<VTDecompressionSession>>,
    format: Option<CFRetained<CMFormatDescription>>,
    parameters: (Vec<u8>, Vec<u8>),
}

// VideoToolbox sessions may be used from any one thread at a time.
unsafe impl Send for LiveDecoder {}

pub fn h264_decoder(sink: Arc<Sink>) -> Result<Box<dyn Decoder>, String> {
    Ok(Box::new(LiveDecoder {
        output: Arc::new(Output {
            sink,
            rotation: AtomicI32::new(0),
            pool: Mutex::new(None),
        }),
        session: None,
        format: None,
        parameters: (Vec::new(), Vec::new()),
    }))
}

impl LiveDecoder {
    /// A new session whenever the SPS or PPS change.
    fn configure(&mut self, sps: Vec<u8>, pps: Vec<u8>) -> Result<(), String> {
        if self.session.is_some() && self.parameters == (sps.clone(), pps.clone()) {
            return Ok(());
        }
        self.invalidate();
        let pointers = [
            NonNull::new(sps.as_ptr() as *mut u8).ok_or("Empty SPS.")?,
            NonNull::new(pps.as_ptr() as *mut u8).ok_or("Empty PPS.")?,
        ];
        let sizes = [sps.len(), pps.len()];
        let mut format: *const CMFormatDescription = std::ptr::null();
        // SAFETY: two parameter sets with their sizes; the description is returned at +1.
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                2,
                NonNull::new_unchecked(pointers.as_ptr() as *mut NonNull<u8>),
                NonNull::new_unchecked(sizes.as_ptr() as *mut usize),
                4,
                NonNull::from(&mut format),
            )
        };
        let format = NonNull::new(format as *mut CMFormatDescription)
            .filter(|_| status == 0)
            .ok_or_else(|| format!("This Mac cannot decode this stream ({status})."))?;
        // SAFETY: the create call returned it retained.
        let format = unsafe { CFRetained::from_raw(format) };
        let attributes = pixel_format(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
        let callback = VTDecompressionOutputCallbackRecord {
            decompressionOutputCallback: Some(decoded),
            decompressionOutputRefCon: Arc::as_ptr(&self.output) as *mut c_void,
        };
        let mut session: *mut VTDecompressionSession = null_mut();
        // SAFETY: a format description and BGRA-free 420f attributes; the session is returned at +1.
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(as_cf(&attributes)),
                &callback,
                NonNull::from(&mut session),
            )
        };
        let session = NonNull::new(session)
            .filter(|_| status == 0)
            .ok_or_else(|| format!("VideoToolbox could not start ({status})."))?;
        // SAFETY: as above.
        self.session = Some(unsafe { CFRetained::from_raw(session) });
        self.format = Some(format);
        self.parameters = (sps, pps);
        Ok(())
    }

    fn invalidate(&mut self) {
        if let Some(session) = self.session.take() {
            // SAFETY: a live session, invalidated once.
            unsafe { session.invalidate() };
        }
    }
}

impl Decoder for LiveDecoder {
    fn set_rotation(&mut self, degrees: i32) {
        self.output.rotation.store(degrees, Ordering::Relaxed);
    }

    fn decode(&mut self, access_unit: &[u8], _key: bool) -> Result<(), String> {
        let avcc = h264::annex_b_to_avcc(access_unit);
        if let (Some(sps), Some(pps)) = (avcc.sps, avcc.pps) {
            self.configure(sps, pps)?;
        }
        let (Some(session), Some(format)) = (&self.session, &self.format) else {
            return Ok(());
        };
        if avcc.sample.is_empty() {
            return Ok(());
        }
        let mut sample = avcc.sample;
        let mut block: *mut CMBlockBuffer = null_mut();
        // SAFETY: CoreMedia copies nothing: the block wraps `sample`, which outlives the
        // synchronous decode below, and is told not to free it.
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                sample.as_mut_ptr() as *mut c_void,
                sample.len(),
                objc2_core_foundation::kCFAllocatorNull,
                std::ptr::null(),
                0,
                sample.len(),
                0,
                NonNull::from(&mut block),
            )
        };
        let block = NonNull::new(block).filter(|_| status == 0).ok_or("No memory for the video.")?;
        // SAFETY: returned at +1.
        let block = unsafe { CFRetained::from_raw(block) };
        let timing = CMSampleTimingInfo {
            duration: unsafe { kCMTimeInvalid },
            presentationTimeStamp: unsafe { kCMTimeInvalid },
            decodeTimeStamp: unsafe { kCMTimeInvalid },
        };
        let size = sample.len();
        let mut buffer: *mut CMSampleBuffer = null_mut();
        // SAFETY: one sample of `size` bytes in `block`, described by `format`.
        let status = unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(format),
                1,
                1,
                &timing,
                1,
                &size,
                NonNull::from(&mut buffer),
            )
        };
        let buffer = NonNull::new(buffer).filter(|_| status == 0).ok_or("No memory for the video.")?;
        // SAFETY: returned at +1.
        let buffer = unsafe { CFRetained::from_raw(buffer) };
        // SAFETY: a synchronous decode; the output callback runs before it returns.
        let status = unsafe {
            session.decode_frame(&buffer, VTDecodeFrameFlags(0), null_mut(), null_mut())
        };
        drop(sample);
        if status != 0 {
            return Err(format!("VideoToolbox error {status}"));
        }
        Ok(())
    }
}

impl Drop for LiveDecoder {
    fn drop(&mut self) {
        self.invalidate();
    }
}

struct FileEncoder {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    size: (u32, u32),
    started: bool,
}

// The writer is driven from the recording's one thread.
unsafe impl Send for FileEncoder {}

pub fn encoder(
    path: &Path,
    width: u32,
    height: u32,
    _frame_rate: u32,
    bits_per_second: u32,
) -> Result<Recorder, String> {
    let (width, height) = (width.max(2) & !1, height.max(2) & !1);
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    // SAFETY: AVFoundation's documented constructors with keys from its own headers.
    unsafe {
        let file_type = AVFileTypeMPEG4.ok_or("MP4 isn't available.")?;
        let writer = AVAssetWriter::assetWriterWithURL_fileType_error(&url, file_type)
            .map_err(|error| error.localizedDescription().to_string())?;
        let number = |value: u32| object(NSNumber::new_u32(value));
        let compression = NSDictionary::from_retained_objects(
            &[AVVideoAverageBitRateKey.ok_or("H.264 isn't available.")?],
            &[number(bits_per_second)],
        );
        let codec = object(NSString::from_str(&AVVideoCodecTypeH264.ok_or("H.264 isn't available.")?.to_string()));
        let settings = NSDictionary::from_retained_objects(
            &[
                AVVideoCodecKey.ok_or("H.264 isn't available.")?,
                AVVideoWidthKey.ok_or("H.264 isn't available.")?,
                AVVideoHeightKey.ok_or("H.264 isn't available.")?,
                AVVideoCompressionPropertiesKey.ok_or("H.264 isn't available.")?,
            ],
            &[codec, number(width), number(height), object(compression)],
        );
        let media = AVMediaTypeVideo.ok_or("Video isn't available.")?;
        let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(media, Some(&settings));
        input.setExpectsMediaDataInRealTime(true);
        let attributes = pixel_format(kCVPixelFormatType_32BGRA);
        let adaptor = AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(
            &input,
            Some(&attributes),
        );
        if !writer.canAddInput(&input) {
            return Err("The recording couldn't be started.".into());
        }
        writer.addInput(&input);
        if !writer.startWriting() {
            return Err(writer
                .error()
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_else(|| "The recording couldn't be started.".into()));
        }
        Ok(Recorder {
            encoder: Box::new(FileEncoder {
                writer,
                input,
                adaptor,
                size: (width, height),
                started: false,
            }),
            mime_type: "video/mp4;codecs=avc1",
        })
    }
}

impl Encoder for FileEncoder {
    fn push(&mut self, bgra: &[u8], width: u32, height: u32, time: f64) -> Result<(), String> {
        // SAFETY: (all below) the writer's documented calls; the pool's buffer is locked while written.
        unsafe {
            if !self.started {
                self.writer.startSessionAtSourceTime(CMTime::with_seconds(time.max(0.), 600));
                self.started = true;
            }
            if !self.input.isReadyForMoreMediaData() {
                return Ok(());
            }
            let pool = self.adaptor.pixelBufferPool().ok_or("The recording stopped.")?;
            let mut buffer: *mut CVPixelBuffer = null_mut();
            if CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut buffer)) != kCVReturnSuccess {
                return Err("No memory for the recording.".into());
            }
            let buffer = CFRetained::from_raw(NonNull::new(buffer).ok_or("No memory for the recording.")?);
            CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags(0));
            let base = CVPixelBufferGetBaseAddress(&buffer) as *mut u8;
            let stride = CVPixelBufferGetBytesPerRow(&buffer);
            let (out_width, out_height) = self.size;
            let rows = out_height.min(height) as usize;
            let row = (out_width.min(width) as usize) * 4;
            if !base.is_null() {
                for y in 0..rows {
                    let source = &bgra[y * width as usize * 4..][..row];
                    std::ptr::copy_nonoverlapping(source.as_ptr(), base.add(y * stride), row);
                }
            }
            CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0));
            if !self.adaptor.appendPixelBuffer_withPresentationTime(&buffer, CMTime::with_seconds(time.max(0.), 600)) {
                return Err(self
                    .writer
                    .error()
                    .map(|e| e.localizedDescription().to_string())
                    .unwrap_or_else(|| "Recording failed.".into()));
            }
        }
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
        let (done, finished) = std::sync::mpsc::channel();
        // SAFETY: the writer's documented completion; the handler runs on another queue.
        unsafe {
            self.input.markAsFinished();
            let handler = RcBlock::new(move || {
                let _ = done.send(());
            });
            self.writer.finishWritingWithCompletionHandler(&handler);
        }
        let _ = finished.recv_timeout(std::time::Duration::from_secs(30));
        // SAFETY: reading the finished writer's status.
        let status = unsafe { self.writer.status() };
        if status == AVAssetWriterStatus::Completed {
            Ok(())
        } else {
            Err(unsafe { self.writer.error() }
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_else(|| "The recording couldn't be finished.".into()))
        }
    }
}
