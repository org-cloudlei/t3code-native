//! GStreamer, opened with `dlopen` the first time a video plays, so the app starts and runs
//! without it and says what is missing instead. Only the stable C ABI of GStreamer 1.x is used.
//!
//! Playback is `playbin` (its own audio sink keeps sound in step with the frames) feeding BGRA
//! frames to an `appsink`; live H.264 is `appsrc ! decodebin`; recordings are `appsrc` into the
//! first H.264 encoder installed and `mp4mux`, else VP8 in WebM.

use super::{Decoder, Encoder, Frame, Playback, Recorder, Sink};
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, OnceLock};

type Ptr = *mut c_void;
type GBool = c_int;

#[repr(C)]
struct MiniObject {
    gtype: usize,
    refcount: c_int,
    lockstate: c_int,
    flags: c_uint,
    copy: Ptr,
    dispose: Ptr,
    free: Ptr,
    priv_uint: c_uint,
    priv_pointer: Ptr,
}

#[repr(C)]
struct Message {
    mini: MiniObject,
    kind: c_uint,
}

#[repr(C)]
struct Buffer {
    mini: MiniObject,
    pool: Ptr,
    pts: u64,
    dts: u64,
    duration: u64,
    offset: u64,
    offset_end: u64,
}

#[repr(C)]
struct MapInfo {
    memory: Ptr,
    flags: c_uint,
    data: *mut u8,
    size: usize,
    maxsize: usize,
    user_data: [Ptr; 4],
    reserved: [Ptr; 4],
}

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *mut c_char,
}

type SinkCallback = unsafe extern "C" fn(Ptr, Ptr) -> c_int;

#[repr(C)]
struct AppSinkCallbacks {
    eos: Option<unsafe extern "C" fn(Ptr, Ptr)>,
    new_preroll: Option<SinkCallback>,
    new_sample: Option<SinkCallback>,
    new_event: Option<SinkCallback>,
    propose_allocation: Ptr,
    reserved: [Ptr; 2],
}

const STATE_NULL: c_int = 1;
const STATE_PAUSED: c_int = 3;
const STATE_PLAYING: c_int = 4;
const FORMAT_TIME: c_int = 3;
const SEEK_FLUSH: c_int = 1;
const SEEK_ACCURATE: c_int = 1 << 1;
const MESSAGE_EOS: c_uint = 1;
const MESSAGE_ERROR: c_uint = 1 << 1;
const MESSAGE_STATE_CHANGED: c_uint = 1 << 6;
const MESSAGE_DURATION_CHANGED: c_uint = 1 << 18;
const MESSAGE_ASYNC_DONE: c_uint = 1 << 21;
const BUS_PASS: c_int = 1;
const BUFFER_DELTA_UNIT: c_uint = 1 << 13;
const MAP_READ: c_uint = 1;
const CLOCK_NONE: u64 = u64::MAX;

macro_rules! api {
    ($($lib:ident { $($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)* })*) => {
        #[allow(non_snake_case)]
        struct Api {
            $($($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*)*
            g_object_set: unsafe extern "C" fn(Ptr, *const c_char, ...),
        }

        fn load() -> Result<Api, String> {
            $(let $lib = library(stringify!($lib))?;)*
            let gobject = library("gobject")?;
            // SAFETY: each symbol is the C function of that name, called with its C signature.
            unsafe {
                Ok(Api {
                    $($($name: std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(
                        symbol($lib, stringify!($name))?,
                    ),)*)*
                    g_object_set: std::mem::transmute::<Ptr, unsafe extern "C" fn(Ptr, *const c_char, ...)>(
                        symbol(gobject, "g_object_set")?,
                    ),
                })
            }
        }
    };
}

api! {
    glib {
        g_error_free: fn(*mut GError);
        g_free: fn(Ptr);
    }
    gstreamer {
        gst_init_check: fn(*mut c_int, Ptr, *mut *mut GError) -> GBool;
        gst_parse_launch: fn(*const c_char, *mut *mut GError) -> Ptr;
        gst_parse_bin_from_description: fn(*const c_char, GBool, *mut *mut GError) -> Ptr;
        gst_element_factory_find: fn(*const c_char) -> Ptr;
        gst_element_set_state: fn(Ptr, c_int) -> c_int;
        gst_bin_get_by_name: fn(Ptr, *const c_char) -> Ptr;
        gst_element_get_bus: fn(Ptr) -> Ptr;
        gst_bus_set_sync_handler: fn(Ptr, Option<unsafe extern "C" fn(Ptr, *mut Message, Ptr) -> c_int>, Ptr, Option<unsafe extern "C" fn(Ptr)>);
        gst_bus_timed_pop_filtered: fn(Ptr, u64, c_uint) -> *mut Message;
        gst_message_parse_error: fn(*mut Message, *mut *mut GError, *mut *mut c_char);
        gst_element_seek_simple: fn(Ptr, c_int, c_int, i64) -> GBool;
        gst_element_query_position: fn(Ptr, c_int, *mut i64) -> GBool;
        gst_element_query_duration: fn(Ptr, c_int, *mut i64) -> GBool;
        gst_object_unref: fn(Ptr);
        gst_object_ref_sink: fn(Ptr) -> Ptr;
        gst_mini_object_unref: fn(Ptr);
        gst_sample_get_buffer: fn(Ptr) -> *mut Buffer;
        gst_sample_get_caps: fn(Ptr) -> Ptr;
        gst_caps_get_structure: fn(Ptr, c_uint) -> Ptr;
        gst_structure_get_int: fn(Ptr, *const c_char, *mut c_int) -> GBool;
        gst_buffer_map: fn(*mut Buffer, *mut MapInfo, c_uint) -> GBool;
        gst_buffer_unmap: fn(*mut Buffer, *mut MapInfo);
        gst_buffer_new_allocate: fn(Ptr, usize, Ptr) -> *mut Buffer;
        gst_buffer_fill: fn(*mut Buffer, usize, *const c_void, usize) -> usize;
        gst_caps_from_string: fn(*const c_char) -> Ptr;
    }
    gstapp {
        gst_app_sink_set_callbacks: fn(Ptr, *mut AppSinkCallbacks, Ptr, Option<unsafe extern "C" fn(Ptr)>);
        gst_app_sink_pull_sample: fn(Ptr) -> Ptr;
        gst_app_sink_pull_preroll: fn(Ptr) -> Ptr;
        gst_app_src_push_buffer: fn(Ptr, *mut Buffer) -> c_int;
        gst_app_src_end_of_stream: fn(Ptr) -> c_int;
        gst_app_src_set_caps: fn(Ptr, Ptr);
    }
}

fn library(name: &str) -> Result<Ptr, String> {
    let file = match name {
        "glib" => "libglib-2.0.so.0",
        "gobject" => "libgobject-2.0.so.0",
        "gstreamer" => "libgstreamer-1.0.so.0",
        _ => "libgstapp-1.0.so.0",
    };
    let path = CString::new(file).map_err(|e| e.to_string())?;
    // SAFETY: dlopen with a valid C string; the handle is never closed.
    let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
    if handle.is_null() {
        return Err(MISSING.into());
    }
    Ok(handle)
}

fn symbol(library: Ptr, name: &str) -> Result<Ptr, String> {
    let c_name = CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: a symbol lookup in a library this module opened.
    let pointer = unsafe { libc::dlsym(library, c_name.as_ptr()) };
    if pointer.is_null() {
        return Err(format!("GStreamer is too old: {name} is missing."));
    }
    Ok(pointer)
}

const MISSING: &str = "Videos play through GStreamer, which isn't installed. Install GStreamer \
                       with its base, good and libav plugins (gstreamer1.0-plugins-good and \
                       gstreamer1.0-libav on Debian and Ubuntu), then restart T3 Code.";

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let api = load()?;
        let mut error = null_mut();
        // SAFETY: gst_init_check accepts null arguments and reports failure through `error`.
        if unsafe { (api.gst_init_check)(null_mut(), null_mut(), &mut error) } == 0 {
            return Err(take_error(&api, error).unwrap_or_else(|| MISSING.into()));
        }
        Ok(api)
    })
    .as_ref()
    .map_err(Clone::clone)
}

pub fn unavailable() -> Option<String> {
    api().err()
}

fn take_error(api: &Api, error: *mut GError) -> Option<String> {
    if error.is_null() {
        return None;
    }
    // SAFETY: a GError GStreamer handed over; its message is a C string, freed with it.
    unsafe {
        let message = CStr::from_ptr((*error).message).to_string_lossy().into_owned();
        (api.g_error_free)(error);
        Some(message)
    }
}

fn c(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// A GStreamer object reference, unreffed on drop. GStreamer objects are thread-safe.
struct Object(Ptr);

unsafe impl Send for Object {}
unsafe impl Sync for Object {}

impl Drop for Object {
    fn drop(&mut self) {
        if let Ok(api) = api()
            && !self.0.is_null()
        {
            // SAFETY: this module owns one reference to the object.
            unsafe { (api.gst_object_unref)(self.0) };
        }
    }
}

fn parse(api: &Api, description: &str) -> Result<Object, String> {
    let description = c(description);
    let mut error = null_mut();
    // SAFETY: a valid description; the result is a new reference or null with `error` set.
    let element = unsafe { (api.gst_parse_launch)(description.as_ptr(), &mut error) };
    let element_error = take_error(api, error);
    if let Some(message) = element_error {
        drop(owned(api, element));
        return Err(message);
    }
    owned(api, element).ok_or_else(|| "The video pipeline couldn't be built.".into())
}

/// Takes the floating reference GStreamer's constructors return, so dropping it is ours to do.
fn owned(api: &Api, element: Ptr) -> Option<Object> {
    // SAFETY: a new, possibly floating, object reference.
    (!element.is_null()).then(|| Object(unsafe { (api.gst_object_ref_sink)(element) }))
}

fn child(api: &Api, bin: &Object, name: &str) -> Result<Object, String> {
    let name = c(name);
    // SAFETY: `bin` is a live bin; the result is a new reference or null.
    let element = unsafe { (api.gst_bin_get_by_name)(bin.0, name.as_ptr()) };
    if element.is_null() {
        return Err("The video pipeline is missing an element.".into());
    }
    Ok(Object(element))
}

fn has_element(api: &Api, name: &str) -> bool {
    let name = c(name);
    // SAFETY: a lookup by name; a found factory is a new reference.
    let factory = unsafe { (api.gst_element_factory_find)(name.as_ptr()) };
    if factory.is_null() {
        return false;
    }
    drop(Object(factory));
    true
}

fn set_state(api: &Api, element: &Object, state: c_int) -> Result<(), String> {
    // SAFETY: a live element.
    if unsafe { (api.gst_element_set_state)(element.0, state) } == 0 {
        return Err("The video couldn't start.".into());
    }
    Ok(())
}

fn set_caps(api: &Api, element: &Object, property: &str, caps: &str) {
    let caps = c(caps);
    let property = c(property);
    // SAFETY: caps parsed from a string; g_object_set takes its own reference.
    unsafe {
        let caps = (api.gst_caps_from_string)(caps.as_ptr());
        if caps.is_null() {
            return;
        }
        (api.g_object_set)(element.0, property.as_ptr(), caps, null_mut::<c_void>());
        (api.gst_mini_object_unref)(caps);
    }
}

/// Copies a sample's BGRA pixels into a frame.
unsafe fn sample_frame(api: &Api, sample: Ptr) -> Option<Frame> {
    if sample.is_null() {
        return None;
    }
    // SAFETY: (all below) a sample GStreamer handed over; the buffer is mapped only while copied.
    let frame = unsafe {
        let caps = (api.gst_sample_get_caps)(sample);
        let buffer = (api.gst_sample_get_buffer)(sample);
        let structure = if caps.is_null() { null_mut() } else { (api.gst_caps_get_structure)(caps, 0) };
        let (mut width, mut height) = (0, 0);
        if structure.is_null()
            || buffer.is_null()
            || (api.gst_structure_get_int)(structure, c"width".as_ptr(), &mut width) == 0
            || (api.gst_structure_get_int)(structure, c"height".as_ptr(), &mut height) == 0
        {
            None
        } else {
            let mut map: MapInfo = std::mem::zeroed();
            if (api.gst_buffer_map)(buffer, &mut map, MAP_READ) == 0 {
                None
            } else {
                let (width, height) = (width.max(0) as u32, height.max(0) as u32);
                let row = width as usize * 4;
                let len = row * height as usize;
                let pixels = (map.size >= len)
                    .then(|| std::slice::from_raw_parts(map.data, len).to_vec());
                (api.gst_buffer_unmap)(buffer, &mut map);
                pixels.and_then(|pixels| Frame::bgra(width, height, pixels))
            }
        }
    };
    // SAFETY: the sample is ours to release.
    unsafe { (api.gst_mini_object_unref)(sample) };
    frame
}

/// What the streaming threads hold: the sink, kept alive until GStreamer lets go of it.
struct Shared {
    sink: Arc<Sink>,
}

unsafe extern "C" fn on_sample(appsink: Ptr, data: Ptr) -> c_int {
    // SAFETY: `data` is the `Shared` registered with these callbacks.
    let shared = unsafe { &*(data as *const Shared) };
    if let Ok(api) = api()
        && let Some(frame) = unsafe { sample_frame(api, (api.gst_app_sink_pull_sample)(appsink)) }
    {
        shared.sink.frame(frame);
    }
    0
}

unsafe extern "C" fn on_preroll(appsink: Ptr, data: Ptr) -> c_int {
    // SAFETY: as in `on_sample`.
    let shared = unsafe { &*(data as *const Shared) };
    if let Ok(api) = api()
        && let Some(frame) = unsafe { sample_frame(api, (api.gst_app_sink_pull_preroll)(appsink)) }
    {
        shared.sink.frame(frame);
        shared.sink.moved();
    }
    0
}

unsafe extern "C" fn on_message(_bus: Ptr, message: *mut Message, data: Ptr) -> c_int {
    // SAFETY: `data` is the `Shared` registered with the handler; `message` is a live message.
    let shared = unsafe { &*(data as *const Shared) };
    let kind = unsafe { (*message).kind };
    let Ok(api) = api() else { return BUS_PASS };
    match kind {
        MESSAGE_ERROR => {
            let (mut error, mut debug) = (null_mut(), null_mut());
            // SAFETY: an error message; both outputs are ours to free.
            unsafe {
                (api.gst_message_parse_error)(message, &mut error, &mut debug);
                if !debug.is_null() {
                    (api.g_free)(debug as Ptr);
                }
            }
            shared.sink.error(take_error(api, error).unwrap_or_else(|| "Playback failed.".into()));
        }
        MESSAGE_EOS => shared.sink.ended(),
        MESSAGE_DURATION_CHANGED | MESSAGE_ASYNC_DONE | MESSAGE_STATE_CHANGED => shared.sink.moved(),
        _ => {}
    }
    BUS_PASS
}

unsafe extern "C" fn release(data: Ptr) {
    // SAFETY: the `Box<Shared>` leaked when the callback was registered, released once.
    drop(unsafe { Box::from_raw(data as *mut Shared) });
}

fn shared(sink: &Arc<Sink>) -> Ptr {
    Box::into_raw(Box::new(Shared { sink: sink.clone() })) as Ptr
}

fn watch(api: &Api, pipeline: &Object, sink: &Arc<Sink>) {
    // SAFETY: the bus outlives the handler; `release` frees its data when it is replaced.
    unsafe {
        let bus = (api.gst_element_get_bus)(pipeline.0);
        if bus.is_null() {
            return;
        }
        (api.gst_bus_set_sync_handler)(bus, Some(on_message), shared(sink), Some(release));
        (api.gst_object_unref)(bus);
    }
}

fn unwatch(api: &Api, pipeline: &Object) {
    // SAFETY: as in `watch`; replacing the handler releases the old data.
    unsafe {
        let bus = (api.gst_element_get_bus)(pipeline.0);
        if !bus.is_null() {
            (api.gst_bus_set_sync_handler)(bus, None, null_mut(), None);
            (api.gst_object_unref)(bus);
        }
    }
}

fn deliver_frames(api: &Api, appsink: &Object, sink: &Arc<Sink>, preroll: bool) {
    let mut callbacks = AppSinkCallbacks {
        eos: None,
        new_preroll: preroll.then_some(on_preroll as SinkCallback),
        new_sample: Some(on_sample),
        new_event: None,
        propose_allocation: null_mut(),
        reserved: [null_mut(); 2],
    };
    // SAFETY: appsink copies the callback table; `release` frees `Shared` when it is done.
    unsafe {
        (api.gst_app_sink_set_callbacks)(appsink.0, &mut callbacks, shared(sink), Some(release));
    }
}

/// Converts whatever comes in to square-pixel BGRA at a size the UI picks.
fn converter(api: &Api) -> &'static str {
    if has_element(api, "videoconvertscale") {
        "videoconvertscale"
    } else {
        "videoconvert ! videoscale"
    }
}

struct Player {
    pipeline: Object,
    size: Object,
    last_size: Mutex<(u32, u32)>,
}

pub fn open(url: &str, sink: Arc<Sink>) -> Result<Box<dyn Playback>, String> {
    let api = api()?;
    let convert = converter(api);
    let description = format!(
        "{convert} ! capsfilter name=size caps=video/x-raw,format=BGRA,pixel-aspect-ratio=1/1 \
         ! appsink name=frames max-buffers=2"
    );
    let description = c(&description);
    let mut error = null_mut();
    // SAFETY: a valid description; the bin's unlinked pads become ghost pads.
    let bin = unsafe { (api.gst_parse_bin_from_description)(description.as_ptr(), 1, &mut error) };
    let bin = owned(api, bin);
    if let Some(message) = take_error(api, error) {
        return Err(message);
    }
    let bin = bin.ok_or("The video pipeline couldn't be built.")?;
    let appsink = child(api, &bin, "frames")?;
    let size = child(api, &bin, "size")?;
    let pipeline = parse(api, "playbin")?;
    let uri = c(url);
    // SAFETY: string and object properties playbin declares; it takes its own references.
    unsafe {
        (api.g_object_set)(pipeline.0, c"uri".as_ptr(), uri.as_ptr(), null_mut::<c_void>());
        (api.g_object_set)(pipeline.0, c"video-sink".as_ptr(), bin.0, null_mut::<c_void>());
    }
    deliver_frames(api, &appsink, &sink, true);
    watch(api, &pipeline, &sink);
    set_state(api, &pipeline, STATE_PAUSED)?;
    Ok(Box::new(Player {
        pipeline,
        size,
        last_size: Mutex::new((0, 0)),
    }))
}

impl Playback for Player {
    fn play(&self) {
        if let Ok(api) = api() {
            let _ = set_state(api, &self.pipeline, STATE_PLAYING);
        }
    }

    fn pause(&self) {
        if let Ok(api) = api() {
            let _ = set_state(api, &self.pipeline, STATE_PAUSED);
        }
    }

    fn seek(&self, seconds: f64) {
        if let Ok(api) = api() {
            let at = (seconds.max(0.) * 1e9) as i64;
            // SAFETY: a live pipeline.
            unsafe {
                (api.gst_element_seek_simple)(self.pipeline.0, FORMAT_TIME, SEEK_FLUSH | SEEK_ACCURATE, at);
            }
        }
    }

    fn set_volume(&self, volume: f64, muted: bool) {
        if let Ok(api) = api() {
            // SAFETY: playbin's double `volume` and boolean `mute`, passed as C varargs.
            unsafe {
                (api.g_object_set)(
                    self.pipeline.0,
                    c"volume".as_ptr(),
                    volume.clamp(0., 1.),
                    c"mute".as_ptr(),
                    muted as c_int,
                    null_mut::<c_void>(),
                );
            }
        }
    }

    fn position(&self) -> Option<f64> {
        let api = api().ok()?;
        let mut at = 0i64;
        // SAFETY: a live pipeline.
        (unsafe { (api.gst_element_query_position)(self.pipeline.0, FORMAT_TIME, &mut at) } != 0
            && at >= 0)
            .then(|| at as f64 / 1e9)
    }

    fn duration(&self) -> Option<f64> {
        let api = api().ok()?;
        let mut length = 0i64;
        // SAFETY: a live pipeline.
        (unsafe { (api.gst_element_query_duration)(self.pipeline.0, FORMAT_TIME, &mut length) } != 0
            && length > 0)
            .then(|| length as f64 / 1e9)
    }

    fn set_output_size(&self, width: u32, height: u32) {
        let Ok(api) = api() else { return };
        let (width, height) = (width.max(2) & !1, height.max(2) & !1);
        let Ok(mut last) = self.last_size.lock() else { return };
        if *last == (width, height) {
            return;
        }
        *last = (width, height);
        set_caps(
            api,
            &self.size,
            "caps",
            &format!(
                "video/x-raw,format=BGRA,pixel-aspect-ratio=1/1,width={width},height={height}"
            ),
        );
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Ok(api) = api() {
            let _ = set_state(api, &self.pipeline, STATE_NULL);
            unwatch(api, &self.pipeline);
        }
    }
}

struct LiveDecoder {
    pipeline: Object,
    source: Object,
    flip: Option<Object>,
    rotation: i32,
}

pub fn h264_decoder(sink: Arc<Sink>) -> Result<Box<dyn Decoder>, String> {
    let api = api()?;
    let convert = converter(api);
    let flip = if has_element(api, "videoflip") { "videoflip name=flip ! " } else { "" };
    let pipeline = parse(
        api,
        &format!(
            "appsrc name=units is-live=true format=time \
             caps=video/x-h264,stream-format=byte-stream,alignment=au \
             ! decodebin ! {flip}{convert} ! video/x-raw,format=BGRA,pixel-aspect-ratio=1/1 \
             ! appsink name=frames sync=false max-buffers=2"
        ),
    )?;
    let source = child(api, &pipeline, "units")?;
    let appsink = child(api, &pipeline, "frames")?;
    let flip = child(api, &pipeline, "flip").ok();
    deliver_frames(api, &appsink, &sink, false);
    watch(api, &pipeline, &sink);
    set_state(api, &pipeline, STATE_PLAYING)?;
    Ok(Box::new(LiveDecoder {
        pipeline,
        source,
        flip,
        rotation: 0,
    }))
}

fn push(api: &Api, source: &Object, data: &[u8], pts: u64, delta: bool) -> Result<(), String> {
    // SAFETY: a new buffer filled with `data`; appsrc takes ownership of it.
    unsafe {
        let buffer = (api.gst_buffer_new_allocate)(null_mut(), data.len(), null_mut());
        if buffer.is_null() {
            return Err("No memory for the video.".into());
        }
        (api.gst_buffer_fill)(buffer, 0, data.as_ptr() as *const c_void, data.len());
        (*buffer).pts = pts;
        (*buffer).dts = CLOCK_NONE;
        if delta {
            (*buffer).mini.flags |= BUFFER_DELTA_UNIT;
        }
        if (api.gst_app_src_push_buffer)(source.0, buffer) != 0 {
            return Err("The video pipeline stopped.".into());
        }
    }
    Ok(())
}

impl Decoder for LiveDecoder {
    fn decode(&mut self, access_unit: &[u8], key: bool) -> Result<(), String> {
        push(api()?, &self.source, access_unit, CLOCK_NONE, !key)
    }

    fn set_rotation(&mut self, degrees: i32) {
        let (Ok(api), Some(flip)) = (api(), &self.flip) else { return };
        if degrees == self.rotation {
            return;
        }
        self.rotation = degrees;
        // `GstVideoOrientationMethod`: identity, 90° clockwise, 180°, 90° counterclockwise.
        let method: c_int = match degrees {
            90 => 1,
            180 => 2,
            -90 => 3,
            _ => 0,
        };
        // SAFETY: videoflip's enum `video-direction`, passed as a C int.
        unsafe {
            (api.g_object_set)(flip.0, c"video-direction".as_ptr(), method, null_mut::<c_void>());
        }
    }
}

impl Drop for LiveDecoder {
    fn drop(&mut self) {
        if let Ok(api) = api() {
            let _ = set_state(api, &self.pipeline, STATE_NULL);
            unwatch(api, &self.pipeline);
        }
    }
}

struct FileEncoder {
    pipeline: Object,
    source: Object,
    caps: (u32, u32),
}

/// The first H.264 encoder installed, with `kbps` as its option.
fn h264_encoder(api: &Api, bits_per_second: u32, frame_rate: u32) -> Option<String> {
    let kbps = (bits_per_second / 1000).max(1);
    let keyframes = frame_rate.max(1) * 2;
    let candidates = [
        ("x264enc", format!("x264enc bitrate={kbps} speed-preset=veryfast key-int-max={keyframes}")),
        ("openh264enc", format!("openh264enc bitrate={bits_per_second}")),
        ("vah264enc", format!("vah264enc bitrate={kbps}")),
        ("vaapih264enc", format!("vaapih264enc bitrate={kbps}")),
        ("nvh264enc", format!("nvh264enc bitrate={kbps}")),
    ];
    candidates
        .into_iter()
        .find(|(name, _)| has_element(api, name))
        .map(|(_, encoder)| encoder)
}

pub fn encoder(
    path: &Path,
    width: u32,
    height: u32,
    frame_rate: u32,
    bits_per_second: u32,
) -> Result<Recorder, String> {
    let api = api()?;
    let (out_width, out_height) = (width.max(2) & !1, height.max(2) & !1);
    let (encode, mime_type) = match h264_encoder(api, bits_per_second, frame_rate) {
        Some(encoder) if has_element(api, "mp4mux") => {
            let parse = if has_element(api, "h264parse") { " ! h264parse" } else { "" };
            (format!("{encoder}{parse} ! mp4mux"), "video/mp4;codecs=avc1")
        }
        _ if has_element(api, "vp8enc") && has_element(api, "webmmux") => (
            format!("vp8enc deadline=1 target-bitrate={bits_per_second} ! webmmux"),
            "video/webm;codecs=vp8",
        ),
        _ => return Err("No video encoder is installed for recordings.".into()),
    };
    let location = path.to_string_lossy().replace('"', "\\\"");
    let convert = converter(api);
    let pipeline = parse(
        api,
        &format!(
            "appsrc name=frames format=time \
             caps=video/x-raw,format=BGRA,width={width},height={height},framerate=0/1 \
             ! {convert} ! video/x-raw,format=I420,width={out_width},height={out_height},\
             pixel-aspect-ratio=1/1 ! {encode} ! filesink location=\"{location}\""
        ),
    )?;
    let source = child(api, &pipeline, "frames")?;
    set_state(api, &pipeline, STATE_PLAYING)?;
    Ok(Recorder {
        encoder: Box::new(FileEncoder {
            pipeline,
            source,
            caps: (width, height),
        }),
        mime_type,
    })
}

impl Encoder for FileEncoder {
    fn push(&mut self, bgra: &[u8], width: u32, height: u32, time: f64) -> Result<(), String> {
        let api = api()?;
        if (width, height) != self.caps {
            self.caps = (width, height);
            let caps = c(&format!(
                "video/x-raw,format=BGRA,width={width},height={height},framerate=0/1"
            ));
            // SAFETY: new caps for appsrc, which takes its own reference.
            unsafe {
                let caps = (api.gst_caps_from_string)(caps.as_ptr());
                if !caps.is_null() {
                    (api.gst_app_src_set_caps)(self.source.0, caps);
                    (api.gst_mini_object_unref)(caps);
                }
            }
        }
        if bgra.len() < width as usize * height as usize * 4 {
            return Err("A recorded frame is smaller than its size.".into());
        }
        push(api, &self.source, bgra, (time.max(0.) * 1e9) as u64, false)
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
        let api = api()?;
        // SAFETY: end of stream, then the pipeline's bus is read until the file is complete.
        let result = unsafe {
            (api.gst_app_src_end_of_stream)(self.source.0);
            let bus = (api.gst_element_get_bus)(self.pipeline.0);
            if bus.is_null() {
                Err("The recording couldn't be finished.".to_owned())
            } else {
                let message = (api.gst_bus_timed_pop_filtered)(
                    bus,
                    30_000_000_000,
                    MESSAGE_EOS | MESSAGE_ERROR,
                );
                (api.gst_object_unref)(bus);
                if message.is_null() {
                    Err("The recording didn't finish in time.".to_owned())
                } else {
                    let result = if (*message).kind == MESSAGE_ERROR {
                        let (mut error, mut debug) = (null_mut(), null_mut());
                        (api.gst_message_parse_error)(message, &mut error, &mut debug);
                        if !debug.is_null() {
                            (api.g_free)(debug as Ptr);
                        }
                        Err(take_error(api, error).unwrap_or_else(|| "Recording failed.".into()))
                    } else {
                        Ok(())
                    };
                    (api.gst_mini_object_unref)(message as Ptr);
                    result
                }
            }
        };
        let _ = set_state(api, &self.pipeline, STATE_NULL);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Sink, encoder, h264_decoder, open, unavailable};

    /// Run with GStreamer on the library path, e.g. a private sysroot's `LD_LIBRARY_PATH` and
    /// `GST_PLUGIN_SYSTEM_PATH_1_0`.
    #[test]
    #[ignore]
    fn records_plays_and_decodes_with_gstreamer() {
        assert_eq!(unavailable(), None);
        let dir = std::env::temp_dir().join(format!("t3-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.mp4");
        let mut recorder = encoder(&path, 64, 48, 30, 2_500_000).unwrap();
        assert_eq!(recorder.mime_type, "video/mp4;codecs=avc1");
        for index in 0..30u32 {
            let shade = (index * 8) as u8;
            let pixels: Vec<u8> = (0..64 * 48).flat_map(|_| [shade, 40, 200, 255]).collect();
            recorder.encoder.push(&pixels, 64, 48, index as f64 / 30.).unwrap();
        }
        recorder.encoder.finish().unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 500);

        let (sink, woken) = Sink::new();
        let url = url::Url::from_file_path(&path).unwrap().to_string();
        let player = open(&url, sink.clone()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut first = None;
        while first.is_none() && std::time::Instant::now() < deadline {
            let _ = woken.recv_blocking();
            let update = sink.take();
            assert!(update.error.is_none(), "{:?}", update.error);
            first = update.frame;
        }
        let first = first.expect("a first frame while paused");
        assert_eq!((first.width, first.height), (64, 48));
        let length = player.duration().unwrap();
        assert!((0.9..1.1).contains(&length), "{length}");
        // Decoding at the size the frame shows: the next frame after a seek comes out smaller.
        player.set_output_size(32, 24);
        player.seek(0.5);
        let mut small = None;
        while small.is_none() && std::time::Instant::now() < deadline {
            let _ = woken.recv_blocking();
            let update = sink.take();
            assert!(update.error.is_none(), "{:?}", update.error);
            small = update.frame.filter(|frame| frame.width == 32);
        }
        assert_eq!(small.map(|frame| (frame.width, frame.height)), Some((32, 24)));
        player.play();
        let mut ended = false;
        while !ended && std::time::Instant::now() < deadline {
            let _ = woken.recv_blocking();
            ended = sink.take().ended;
        }
        assert!(ended);
        drop(player);

        // A live feed: Annex B access units from the same encoder's family, decoded back.
        let units = std::fs::read(std::env::var("T3_H264_FIXTURE").unwrap()).unwrap();
        let (sink, woken) = Sink::new();
        let mut decoder = h264_decoder(sink.clone()).unwrap();
        // An iOS screen in landscape: the portrait framebuffer turns as the screen shows.
        decoder.set_rotation(90);
        let starts: Vec<usize> = (0..units.len().saturating_sub(4))
            .filter(|&i| units[i..i + 4] == [0, 0, 0, 1] && units[i + 4] & 0x1f == 9)
            .collect();
        for (index, &start) in starts.iter().enumerate() {
            let end = starts.get(index + 1).copied().unwrap_or(units.len());
            let unit = &units[start..end];
            let (key, _) = super::super::h264::scan(unit);
            decoder.decode(unit, key).unwrap();
        }
        let mut frame = None;
        while frame.is_none() && std::time::Instant::now() < deadline {
            let _ = woken.recv_blocking();
            let update = sink.take();
            assert!(update.error.is_none(), "{:?}", update.error);
            frame = update.frame;
        }
        let frame = frame.expect("a decoded frame");
        assert_eq!((frame.width, frame.height), (48, 64));
        std::fs::remove_dir_all(&dir).ok();
    }
}
