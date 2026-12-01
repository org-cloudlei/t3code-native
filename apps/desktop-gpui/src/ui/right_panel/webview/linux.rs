//! WebKitGTK on X11. GTK runs on a thread of its own with its own X connection, so GPUI's event
//! loop needs no GLib integration. Each page is a `GtkPlug`, a GTK toplevel reparented into the
//! GPUI window (GTK only paints windows it made, never a foreign window's child), which this
//! side places and maps itself and gives the keyboard with XEmbed's focus messages.
//! Commands cross to the GTK thread on a channel its main loop awaits; events come back on the
//! app's channel. Neither side polls.

use super::{
    ELEMENT_CONTEXT_SCRIPT, PAGE_SCRIPT, Page, PageCommand, PageEvent, PageId, PageOptions, parse_message,
    script_for,
};
use gpui_kit::*;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use raw_window_handle as rwh;
use std::collections::HashMap;
use std::ffi::{c_long, c_ulong};
use webkit2gtk::{LoadEvent, WebViewExt};
use wry::{WebContext, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};
use x11_dl::xlib;

pub const UNAVAILABLE: Option<&str> = None;

enum Message {
    Create {
        id: PageId,
        parent: c_ulong,
        options: PageOptions,
    },
    Place(PageId, Bounds<DevicePixels>),
    Visible(PageId, bool),
    Focus(PageId),
    Command(PageId, PageCommand),
    Destroy(PageId),
}

pub struct Backend {
    messages: async_channel::Sender<Message>,
}

impl Backend {
    pub fn start(events: async_channel::Sender<(PageId, PageEvent)>) -> Result<Self, String> {
        let (messages, inbox) = async_channel::unbounded();
        let (ready, started) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("t3-webkit".into())
            .spawn(move || {
                gtk::gdk::set_allowed_backends("x11");
                if let Err(error) = gtk::init() {
                    let _ = ready.send(Err(format!("GTK could not start: {error}")));
                    return;
                }
                let x = match X::open() {
                    Ok(x) => x,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                let main = glib::MainContext::default();
                let _owner = main.acquire();
                main.spawn_local(async move {
                    let mut host = Host {
                        x: std::rc::Rc::new(x),
                        events,
                        contexts: HashMap::new(),
                        pages: HashMap::new(),
                    };
                    while let Ok(message) = inbox.recv().await {
                        host.handle(message);
                    }
                    gtk::main_quit();
                });
                gtk::main();
            })
            .map_err(|error| error.to_string())?;
        started
            .recv()
            .map_err(|_| "The web view thread stopped.".to_owned())??;
        Ok(Self { messages })
    }

    pub fn create(
        &mut self,
        id: PageId,
        options: PageOptions,
        window: &mut Window,
        _: &mut App,
    ) -> Result<NativePage, String> {
        let parent = rwh::HasWindowHandle::window_handle(window)
            .ok()
            .and_then(|handle| match handle.as_raw() {
                rwh::RawWindowHandle::Xcb(handle) => Some(handle.window.get() as c_ulong),
                rwh::RawWindowHandle::Xlib(handle) => Some(handle.window),
                _ => None,
            })
            .ok_or_else(|| "Web pages need an X11 display (XWayland).".to_owned())?;
        let _ = self.messages.try_send(Message::Create {
            id,
            parent,
            options,
        });
        Ok(NativePage {
            id,
            messages: self.messages.clone(),
        })
    }
}

pub struct NativePage {
    id: PageId,
    messages: async_channel::Sender<Message>,
}

impl NativePage {
    fn post(&self, message: Message) {
        let _ = self.messages.try_send(message);
    }

    pub fn send(&self, command: PageCommand) {
        self.post(Message::Command(self.id, command));
    }

    pub fn focus(&self, _: &mut Window, _: &mut App) {
        self.post(Message::Focus(self.id));
    }

    pub fn set_bounds(&self, bounds: Bounds<DevicePixels>) {
        self.post(Message::Place(self.id, bounds));
    }

    pub fn set_visible(&self, visible: bool) {
        self.post(Message::Visible(self.id, visible));
    }

    pub fn element(&self, page: Page) -> AnyElement {
        canvas(
            move |bounds, window, _| page.place(bounds, window),
            |_, _, _, _| {},
        )
        .size_full()
        .into_any_element()
    }
}

impl Drop for NativePage {
    fn drop(&mut self) {
        self.post(Message::Destroy(self.id));
    }
}

struct LinuxPage {
    // Declared first: the web view goes before the window that holds it.
    webview: wry::WebView,
    plug: gtk::Plug,
    /// The GPUI window, which takes the keyboard back from the page.
    parent: c_ulong,
    bounds: Bounds<DevicePixels>,
    visible: bool,
    focus_pending: bool,
}

impl LinuxPage {
    fn xid(&self) -> Option<c_ulong> {
        let window = self.plug.window()?.downcast::<gdkx11::X11Window>().ok()?;
        Some(window.xid() as c_ulong)
    }
}

struct Host {
    x: std::rc::Rc<X>,
    events: async_channel::Sender<(PageId, PageEvent)>,
    /// One per profile directory, as Electron keeps a partition per profile.
    contexts: HashMap<String, Box<WebContext>>,
    pages: HashMap<PageId, LinuxPage>,
}

impl Host {
    fn handle(&mut self, message: Message) {
        match message {
            Message::Create {
                id,
                parent,
                options,
            } => {
                if let Err(error) = self.create(id, parent, options) {
                    let _ = self.events.try_send((
                        id,
                        PageEvent::LoadFailed {
                            url: String::new(),
                            code: -2,
                            description: error,
                        },
                    ));
                }
            }
            Message::Place(id, bounds) => {
                if let Some(page) = self.pages.get_mut(&id) {
                    // A page that moves leaves GPUI content uncovered where it was.
                    if page.visible && page.bounds.origin != bounds.origin {
                        let _ = self.events.try_send((id, PageEvent::Exposed));
                    }
                    page.bounds = bounds;
                    if let Some(xid) = page.xid() {
                        self.x.move_resize(xid, bounds);
                    }
                    page.plug.resize(bounds.size.width.0.max(1), bounds.size.height.0.max(1));
                }
            }
            Message::Visible(id, visible) => {
                if let Some(page) = self.pages.get_mut(&id) {
                    page.visible = visible;
                    if let Some(xid) = page.xid() {
                        self.x.map(xid, visible);
                        if visible && std::mem::take(&mut page.focus_pending) {
                            self.x.focus_plug(xid);
                        }
                    }
                    if !visible {
                        let _ = self.events.try_send((id, PageEvent::Exposed));
                    }
                }
            }
            Message::Focus(id) => {
                if let Some(page) = self.pages.get_mut(&id) {
                    page.webview.webview().grab_focus();
                    match page.xid() {
                        Some(xid) if page.visible => self.x.focus_plug(xid),
                        // Focus can only go to a mapped window: it waits for the page to show.
                        _ => page.focus_pending = true,
                    }
                }
            }
            Message::Command(id, command) => self.command(id, command),
            Message::Destroy(id) => {
                if let Some(page) = self.pages.remove(&id) {
                    unsafe { page.plug.destroy() };
                }
            }
        }
    }

    fn create(&mut self, id: PageId, parent: c_ulong, options: PageOptions) -> Result<(), String> {
        let key = options
            .data_dir
            .as_ref()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let context = self
            .contexts
            .entry(key)
            .or_insert_with(|| Box::new(WebContext::new(options.data_dir.clone())));
        let plug = gtk::Plug::new(parent as _);
        // The GPUI window's own depth: X composites a child of another visual into its
        // parent itself, and GPUI's frames then never show where the page was.
        if let Some(visual) = GtkWindowExt::screen(&plug).and_then(|screen| screen.rgba_visual()) {
            plug.set_visual(Some(&visual));
        }
        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        plug.add(&container);
        let ipc = self.events.clone();
        let titles = self.events.clone();
        let tabs = self.events.clone();
        let webview = WebViewBuilder::new_with_web_context(context)
            .with_initialization_script_for_main_only(ELEMENT_CONTEXT_SCRIPT, true)
            .with_initialization_script_for_main_only(PAGE_SCRIPT, true)
            .with_incognito(options.incognito)
            .with_devtools(true)
            .with_background_color((255, 255, 255, 255))
            .with_url(options.url.as_deref().unwrap_or("about:blank"))
            .with_ipc_handler(move |request| {
                if let Some(event) = parse_message(request.body()) {
                    let _ = ipc.try_send((id, event));
                }
            })
            .with_document_title_changed_handler(move |title| {
                let _ = titles.try_send((id, PageEvent::Title(title)));
            })
            .with_new_window_req_handler(move |url, _| {
                let _ = tabs.try_send((id, PageEvent::OpenTab(url)));
                wry::NewWindowResponse::Deny
            })
            .build_gtk(&container)
            .map_err(|error| error.to_string())?;
        if options.zoom > 0. && (options.zoom - 1.).abs() > f64::EPSILON {
            let _ = webview.zoom(options.zoom);
        }
        // Realized and painting, but unmapped until GPUI places it: an embedded plug waits for
        // its embedder to map it.
        plug.show_all();
        let page = LinuxPage {
            webview,
            plug,
            parent,
            bounds: Bounds::default(),
            visible: false,
            focus_pending: false,
        };
        if let Some(xid) = page.xid() {
            self.x.map(xid, false);
        }
        self.watch(id, &page.webview.webview());
        self.pages.insert(id, page);
        Ok(())
    }

    /// WebKit's own reports, where they say more than wry passes on.
    fn watch(&self, id: PageId, view: &webkit2gtk::WebView) {
        let send = {
            let events = self.events.clone();
            move |event: PageEvent| {
                let _ = events.try_send((id, event));
            }
        };
        let history = |view: &webkit2gtk::WebView| PageEvent::History {
            back: view.can_go_back(),
            forward: view.can_go_forward(),
        };
        let on_uri = send.clone();
        view.connect_uri_notify(move |view| {
            on_uri(PageEvent::Url(
                view.uri().map(|uri| uri.to_string()).unwrap_or_default(),
            ));
        });
        let on_loading = send.clone();
        view.connect_is_loading_notify(move |view| {
            on_loading(PageEvent::Loading(view.is_loading()));
            on_loading(history(view));
        });
        let on_load = send.clone();
        view.connect_load_changed(move |view, event| {
            if matches!(event, LoadEvent::Committed | LoadEvent::Finished) {
                on_load(history(view));
            }
        });
        let on_failed = send.clone();
        view.connect_load_failed(move |_, _, uri, error| {
            if let Some((code, description)) = chromium_error(error) {
                on_failed(PageEvent::LoadFailed {
                    url: uri.to_owned(),
                    code,
                    description: description.to_owned(),
                });
            }
            false
        });
        let on_tls = send.clone();
        view.connect_load_failed_with_tls_errors(move |_, uri, _, flags| {
            let (code, description) = if flags.contains(gio::TlsCertificateFlags::BAD_IDENTITY) {
                (-200, "ERR_CERT_COMMON_NAME_INVALID")
            } else if flags.intersects(
                gio::TlsCertificateFlags::EXPIRED | gio::TlsCertificateFlags::NOT_ACTIVATED,
            ) {
                (-201, "ERR_CERT_DATE_INVALID")
            } else {
                (-202, "ERR_CERT_AUTHORITY_INVALID")
            };
            on_tls(PageEvent::LoadFailed {
                url: uri.to_owned(),
                code,
                description: description.into(),
            });
            false
        });
        // A press in the page gives it the keyboard; X would otherwise send keys to whichever
        // window the pointer is over.
        let x = self.x.clone();
        view.connect_button_press_event(move |view, _| {
            if let Some(xid) = view
                .toplevel()
                .and_then(|top| top.window())
                .and_then(|window| window.downcast::<gdkx11::X11Window>().ok())
            {
                x.focus_plug(xid.xid() as c_ulong);
            }
            send(PageEvent::Focused);
            glib::Propagation::Proceed
        });
    }

    fn command(&mut self, id: PageId, command: PageCommand) {
        let Some(page) = self.pages.get(&id) else {
            return;
        };
        let webview = &page.webview;
        if let Some(script) = script_for(&command) {
            let _ = webview.evaluate_script(&script);
            return;
        }
        match command {
            PageCommand::Navigate(url) => {
                let _ = webview.load_url(&url);
            }
            PageCommand::Back => {
                let _ = webview.go_back();
            }
            PageCommand::Forward => {
                let _ = webview.go_forward();
            }
            PageCommand::Reload => {
                let _ = webview.reload();
            }
            PageCommand::HardReload => webview.webview().reload_bypass_cache(),
            PageCommand::Zoom(factor) => {
                let _ = webview.zoom(factor);
            }
            PageCommand::Blur => {
                if let Some(xid) = page.xid() {
                    self.x.blur_plug(xid, page.parent);
                }
            }
            PageCommand::DevTools => webview.open_devtools(),
            PageCommand::ClearData => {
                let _ = webview.clear_all_browsing_data();
            }
            PageCommand::ColorScheme(dark) => {
                // WebKitGTK answers `prefers-color-scheme` from GTK's theme, which is the
                // whole process's.
                if let Some(settings) = gtk::Settings::default() {
                    settings.set_gtk_application_prefer_dark_theme(dark.unwrap_or(false));
                }
            }
            PageCommand::Capture(capture) => {
                let events = self.events.clone();
                webview.webview().snapshot(
                    webkit2gtk::SnapshotRegion::Visible,
                    webkit2gtk::SnapshotOptions::NONE,
                    None::<&gio::Cancellable>,
                    move |result| {
                        let png = result
                            .map_err(|error| error.to_string())
                            .and_then(|surface| surface_png(&surface));
                        let _ = events.try_send((id, PageEvent::Captured { id: capture, png }));
                    },
                );
            }
            PageCommand::Stop
            | PageCommand::Find { .. }
            | PageCommand::StopFind
            | PageCommand::Call { .. }
            | PageCommand::WatchFrames(_)
            | PageCommand::Recording(_) => {}
        }
    }
}

/// A snapshot's premultiplied native-endian ARGB, as PNG.
fn surface_png(surface: &gtk::cairo::Surface) -> Result<Vec<u8>, String> {
    let image = gtk::cairo::ImageSurface::try_from(surface.clone())
        .map_err(|_| "The page's snapshot isn't an image.".to_owned())?;
    let (width, height, stride) = (image.width(), image.height(), image.stride());
    if width <= 0 || height <= 0 {
        return Err("The page has nothing to capture.".into());
    }
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    image
        .with_data(|data| {
            for row in data.chunks(stride as usize).take(height as usize) {
                for pixel in row[..width as usize * 4].as_chunks::<4>().0 {
                    let argb = u32::from_ne_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
                    let alpha = (argb >> 24) as u8;
                    let unpremultiply = |channel: u32| {
                        let channel = (channel & 0xff) as u16;
                        if alpha == 0 { 0 } else { (channel * 255 / u16::from(alpha)).min(255) as u8 }
                    };
                    rgba.extend([unpremultiply(argb >> 16), unpremultiply(argb >> 8), unpremultiply(argb), alpha]);
                }
            }
        })
        .map_err(|error| error.to_string())?;
    super::encode_png(rgba, width as u32, height as u32)
}

/// The GIO and WebKit errors a main-frame load fails with, by Chromium's names; `None` for a
/// load that only stopped (`ERR_ABORTED`), such as a download or a newer navigation.
fn chromium_error(error: &glib::Error) -> Option<(i32, &'static str)> {
    use gio::{IOErrorEnum as Io, ResolverError};
    if error.matches(webkit2gtk::NetworkError::Cancelled)
        || error.matches(webkit2gtk::PolicyError::FrameLoadInterruptedByPolicyChange)
        || error.matches(Io::Cancelled)
    {
        return None;
    }
    Some(if error.matches(Io::ConnectionRefused) {
        (-102, "ERR_CONNECTION_REFUSED")
    } else if error.matches(ResolverError::NotFound)
        || error.matches(ResolverError::TemporaryFailure)
    {
        (-105, "ERR_NAME_NOT_RESOLVED")
    } else if error.matches(Io::TimedOut) {
        (-118, "ERR_CONNECTION_TIMED_OUT")
    } else if error.matches(Io::NotConnected) || error.matches(Io::BrokenPipe) {
        (-100, "ERR_CONNECTION_CLOSED")
    } else if error.matches(Io::NetworkUnreachable) || error.matches(Io::HostUnreachable) {
        (-109, "ERR_ADDRESS_UNREACHABLE")
    } else {
        (-2, "ERR_FAILED")
    })
}

/// Xlib on GDK's connection, for what an XEmbed socket would do for its plug.
struct X {
    xlib: xlib::Xlib,
    gdk: gdkx11::X11Display,
    display: *mut xlib::Display,
    xembed: c_ulong,
}

/// `XEMBED_WINDOW_ACTIVATE`, `XEMBED_WINDOW_DEACTIVATE`, `XEMBED_FOCUS_IN`, `XEMBED_FOCUS_OUT`.
const WINDOW_ACTIVATE: c_long = 1;
const WINDOW_DEACTIVATE: c_long = 2;
const FOCUS_IN: c_long = 4;
const FOCUS_OUT: c_long = 5;

impl X {
    fn open() -> Result<Self, String> {
        let xlib = xlib::Xlib::open().map_err(|error| format!("libX11 could not load: {error}"))?;
        let gdk = gtk::gdk::Display::default()
            .and_then(|display| display.downcast::<gdkx11::X11Display>().ok())
            .ok_or_else(|| "GTK has no X11 display.".to_owned())?;
        let display = unsafe { gdkx11::ffi::gdk_x11_display_get_xdisplay(gdk.as_ptr()) } as *mut _;
        let xembed = unsafe { (xlib.XInternAtom)(display, c"_XEMBED".as_ptr(), 0) };
        Ok(Self {
            xlib,
            gdk,
            display,
            xembed,
        })
    }

    fn flush(&self) {
        unsafe { (self.xlib.XFlush)(self.display) };
    }

    /// Runs requests whose X errors GDK would otherwise abort on: the GPUI window can go before
    /// WebKit lets go of the windows inside it, and focus can't go to an unmapped page.
    fn trapped(&self, requests: impl FnOnce()) {
        self.gdk.error_trap_push();
        requests();
        self.flush();
        self.gdk.error_trap_pop_ignored();
    }

    fn move_resize(&self, xid: c_ulong, bounds: Bounds<DevicePixels>) {
        self.trapped(|| unsafe {
            (self.xlib.XMoveResizeWindow)(
                self.display,
                xid,
                bounds.origin.x.0,
                bounds.origin.y.0,
                bounds.size.width.0.max(1) as u32,
                bounds.size.height.0.max(1) as u32,
            );
        });
    }

    fn map(&self, xid: c_ulong, visible: bool) {
        self.trapped(|| unsafe {
            if visible {
                (self.xlib.XMapRaised)(self.display, xid);
            } else {
                (self.xlib.XUnmapWindow)(self.display, xid);
            }
        });
    }

    fn xembed(&self, xid: c_ulong, message: c_long) {
        let mut event: xlib::XEvent = unsafe { std::mem::zeroed() };
        let client = unsafe { &mut event.client_message };
        client.type_ = xlib::ClientMessage;
        client.window = xid;
        client.message_type = self.xembed;
        client.format = 32;
        client.data.set_long(0, xlib::CurrentTime as c_long);
        client.data.set_long(1, message);
        unsafe {
            (self.xlib.XSendEvent)(self.display, xid, 0, xlib::NoEventMask, &mut event);
        }
    }

    /// The page's keyboard focus as an XEmbed socket gives it. X focus stays on the GPUI
    /// window (moving it into the page leaves GPUI's own keyboard dead once it comes back), so
    /// X delivers keys to the page while the pointer is over it.
    fn focus_plug(&self, xid: c_ulong) {
        self.trapped(|| {
            self.xembed(xid, WINDOW_ACTIVATE);
            self.xembed(xid, FOCUS_IN);
        });
    }

    fn blur_plug(&self, xid: c_ulong, _parent: c_ulong) {
        self.trapped(|| {
            self.xembed(xid, FOCUS_OUT);
            self.xembed(xid, WINDOW_DEACTIVATE);
        });
    }
}
