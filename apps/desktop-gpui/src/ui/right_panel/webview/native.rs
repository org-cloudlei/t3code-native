//! WKWebView (macOS) and WebView2 (Windows) through wry, on the UI thread. On macOS the page is
//! a GPUI `NativeView`, which GPUI frames, hides when unpainted, stacks under later content and
//! gives the keyboard; on Windows it is a child window of the GPUI window, over GPUI's content.

use super::{
    ELEMENT_CONTEXT_SCRIPT, PAGE_SCRIPT, Page, PageCommand, PageEvent, PageId, PageOptions, parse_message,
    script_for,
};
use gpui_kit::*;
use std::collections::HashMap;
use wry::{PageLoadEvent, WebContext, WebViewBuilder};

pub const UNAVAILABLE: Option<&str> = None;

pub struct Backend {
    events: async_channel::Sender<(PageId, PageEvent)>,
    /// One per profile directory, as Electron keeps a partition per profile.
    contexts: HashMap<String, Box<WebContext>>,
}

impl Backend {
    pub fn start(events: async_channel::Sender<(PageId, PageEvent)>) -> Result<Self, String> {
        Ok(Self {
            events,
            contexts: HashMap::new(),
        })
    }

    pub fn create(
        &mut self,
        id: PageId,
        options: PageOptions,
        window: &mut Window,
        _cx: &mut App,
    ) -> Result<NativePage, String> {
        let key = options
            .data_dir
            .as_ref()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let context = self
            .contexts
            .entry(key)
            .or_insert_with(|| Box::new(WebContext::new(options.data_dir.clone())));
        let ipc = self.events.clone();
        let titles = self.events.clone();
        let tabs = self.events.clone();
        let loads = self.events.clone();
        let builder = WebViewBuilder::new_with_web_context(context)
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
            .with_on_page_load_handler(move |event, url| {
                let loading = matches!(event, PageLoadEvent::Started);
                let _ = loads.try_send((id, PageEvent::Url(url)));
                let _ = loads.try_send((id, PageEvent::Loading(loading)));
            });

        // wry adds the web view to the window's view; GPUI's native view takes it from there.
        #[cfg(target_os = "macos")]
        let (webview, view) = {
            use wry::WebViewExtMacOS as _;
            let webview = builder
                .build_as_child(&*window)
                .map_err(|error| error.to_string())?;
            let wk = webview.webview();
            let pointer = objc2::rc::Retained::as_ptr(&wk) as *mut std::ffi::c_void;
            unsafe {
                let _: () = objc2::msg_send![&*wk, removeFromSuperview];
            }
            let pointer = std::ptr::NonNull::new(pointer)
                .ok_or_else(|| "The web view has no view.".to_owned())?;
            // SAFETY: a live WKWebView, just taken out of its superview.
            let view = unsafe { NativeView::new(pointer, window, _cx) }
                .map_err(|error| error.to_string())?;
            view.set_background(white(), _cx);
            (webview, view)
        };
        #[cfg(target_os = "windows")]
        let webview = builder
            .with_visible(false)
            .build_as_child(&*window)
            .map_err(|error| error.to_string())?;

        if options.zoom > 0. && (options.zoom - 1.).abs() > f64::EPSILON {
            let _ = webview.zoom(options.zoom);
        }
        failures::watch(&webview, id, self.events.clone());
        Ok(NativePage {
            id,
            #[cfg(target_os = "macos")]
            view,
            webview,
            events: self.events.clone(),
        })
    }
}

pub struct NativePage {
    id: PageId,
    // Declared first: GPUI lets go of the view before wry closes it.
    #[cfg(target_os = "macos")]
    view: NativeView,
    webview: wry::WebView,
    events: async_channel::Sender<(PageId, PageEvent)>,
}

impl NativePage {
    fn history(&self) {
        let back = self.webview.can_go_back().unwrap_or(false);
        let forward = self.webview.can_go_forward().unwrap_or(false);
        let _ = self
            .events
            .try_send((self.id, PageEvent::History { back, forward }));
    }

    pub fn send(&self, command: PageCommand) {
        let webview = &self.webview;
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
            PageCommand::Reload | PageCommand::HardReload => {
                let _ = webview.reload();
            }
            PageCommand::Zoom(factor) => {
                let _ = webview.zoom(factor);
            }
            PageCommand::Blur => {
                #[cfg(target_os = "windows")]
                let _ = webview.focus_parent();
            }
            PageCommand::DevTools => webview.open_devtools(),
            PageCommand::ClearData => {
                let _ = webview.clear_all_browsing_data();
            }
            PageCommand::ColorScheme(_dark) => {
                #[cfg(target_os = "windows")]
                {
                    use wry::WebViewExtWindows as _;
                    let _ = webview.set_theme(match _dark {
                        Some(true) => wry::Theme::Dark,
                        Some(false) => wry::Theme::Light,
                        None => wry::Theme::Auto,
                    });
                }
            }
            PageCommand::Capture(capture) => self.capture(capture),
            PageCommand::Stop
            | PageCommand::Find { .. }
            | PageCommand::StopFind
            | PageCommand::Call { .. }
            | PageCommand::WatchFrames(_)
            | PageCommand::Recording(_) => {}
        }
        self.history();
    }

    /// `takeSnapshotWithConfiguration:` (a viewport-sized NSImage, written out as PNG).
    #[cfg(target_os = "macos")]
    fn capture(&self, capture: u64) {
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        use wry::WebViewExtMacOS as _;
        let (id, events) = (self.id, self.events.clone());
        let block = block2::RcBlock::new(move |image: *mut AnyObject, _error: *mut AnyObject| {
            let png = if image.is_null() {
                Err("The page couldn't be captured.".to_owned())
            } else {
                // SAFETY: `image` is the NSImage the handler was given; NSBitmapImageFileTypePNG is 4.
                unsafe {
                    let tiff: *mut AnyObject = msg_send![image, TIFFRepresentation];
                    let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff];
                    let properties: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
                    let data: *mut AnyObject = if rep.is_null() {
                        std::ptr::null_mut()
                    } else {
                        msg_send![rep, representationUsingType: 4usize, properties: properties]
                    };
                    if data.is_null() {
                        Err("The page couldn't be captured.".to_owned())
                    } else {
                        let length: usize = msg_send![data, length];
                        let bytes: *const u8 = msg_send![data, bytes];
                        Ok(std::slice::from_raw_parts(bytes, length).to_vec())
                    }
                }
            };
            let _ = events.try_send((id, PageEvent::Captured { id: capture, png }));
        });
        let webview = self.webview.webview();
        // SAFETY: a live WKWebView; a nil configuration snapshots its visible bounds.
        unsafe {
            let _: () = msg_send![
                &*webview,
                takeSnapshotWithConfiguration: std::ptr::null::<AnyObject>(),
                completionHandler: &*block
            ];
        }
    }

    /// `ICoreWebView2::CapturePreview` into a memory stream, as PNG.
    #[cfg(target_os = "windows")]
    fn capture(&self, capture: u64) {
        use webview2_com::CapturePreviewCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
        use windows::Win32::System::Com::{STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
        use windows::Win32::UI::Shell::SHCreateMemStream;
        use wry::WebViewExtWindows as _;
        let (id, events) = (self.id, self.events.clone());
        let failed = |events: &async_channel::Sender<(PageId, PageEvent)>, error: String| {
            let _ = events.try_send((id, PageEvent::Captured { id: capture, png: Err(error) }));
        };
        // SAFETY: COM calls on the UI thread that owns the web view.
        let started = unsafe {
            let core = match self.webview.controller().CoreWebView2() {
                Ok(core) => core,
                Err(error) => return failed(&events, error.to_string()),
            };
            let Some(stream) = SHCreateMemStream(None) else {
                return failed(&events, "No memory for the capture.".into());
            };
            let read = stream.clone();
            let done = events.clone();
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                let png = result.map_err(|error| error.to_string()).and_then(|()| {
                    let mut stat = STATSTG::default();
                    read.Stat(&mut stat, STATFLAG_NONAME).map_err(|e| e.to_string())?;
                    read.Seek(0, STREAM_SEEK_SET, None).map_err(|e| e.to_string())?;
                    let mut bytes = vec![0u8; stat.cbSize as usize];
                    let mut got = 0u32;
                    read.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&raw mut got))
                        .ok()
                        .map_err(|e| e.to_string())?;
                    bytes.truncate(got as usize);
                    Ok(bytes)
                });
                let _ = done.try_send((id, PageEvent::Captured { id: capture, png }));
                Ok(())
            }));
            core.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler)
        };
        if let Err(error) = started {
            failed(&events, error.to_string());
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        #[cfg(target_os = "macos")]
        window.focus(&self.view.focus_handle(cx), cx);
        #[cfg(target_os = "windows")]
        {
            let _ = (window, cx);
            let _ = self.webview.focus();
        }
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn set_bounds(&self, _bounds: Bounds<DevicePixels>) {
        #[cfg(target_os = "windows")]
        {
            let _ = self.webview.set_bounds(wry::Rect {
                position: wry::dpi::PhysicalPosition::new(_bounds.origin.x.0, _bounds.origin.y.0)
                    .into(),
                size: wry::dpi::PhysicalSize::new(
                    _bounds.size.width.0.max(1) as u32,
                    _bounds.size.height.0.max(1) as u32,
                )
                .into(),
            });
        }
        self.history();
    }

    pub fn set_visible(&self, _visible: bool) {
        #[cfg(target_os = "windows")]
        let _ = self.webview.set_visible(_visible);
    }

    pub fn element(&self, page: Page) -> AnyElement {
        #[cfg(target_os = "macos")]
        {
            let _ = page;
            self.view.clone().into_any_element()
        }
        #[cfg(target_os = "windows")]
        {
            canvas(move |bounds, window, _| page.place(bounds, window), |_, _, _, _| {})
                .size_full()
                .into_any_element()
        }
    }
}

impl Drop for NativePage {
    fn drop(&mut self) {
        failures::forget(&self.webview);
    }
}

/// Main-frame load failures, which wry doesn't pass on. Electron's error page comes from them.
#[cfg(target_os = "macos")]
mod failures {
    use super::{PageEvent, PageId};
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{msg_send, sel};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::{CStr, c_char};
    use wry::WebViewExtMacOS as _;

    type Events = async_channel::Sender<(PageId, PageEvent)>;

    thread_local! {
        /// Pages by their WKWebView, which the delegate's callbacks name.
        static PAGES: RefCell<HashMap<usize, (PageId, Events)>> = RefCell::default();
    }

    fn key(webview: &wry::WebView) -> usize {
        objc2::rc::Retained::as_ptr(&webview.webview()) as usize
    }

    /// wry's navigation delegate has no failure callbacks: they're added to its class, beside
    /// wry's own methods.
    pub fn watch(webview: &wry::WebView, id: PageId, events: Events) {
        let wk = webview.webview();
        PAGES.with(|pages| pages.borrow_mut().insert(key(webview), (id, events)));
        // SAFETY: a live WKWebView on the main thread; the added methods take the delegate
        // protocol's arguments ("v@:@@@").
        unsafe {
            let delegate: *mut AnyObject = msg_send![&*wk, navigationDelegate];
            if delegate.is_null() {
                return;
            }
            let class = (*delegate).class() as *const _ as *mut objc2::runtime::AnyClass;
            let imp = std::mem::transmute::<
                unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject),
                Imp,
            >(did_fail);
            for selector in [
                sel!(webView:didFailProvisionalNavigation:withError:),
                sel!(webView:didFailNavigation:withError:),
            ] {
                objc2::ffi::class_addMethod(class, selector, imp, c"v@:@@@".as_ptr());
            }
            // WebKit notes which delegate methods exist when the delegate is set.
            let _: () = msg_send![&*wk, setNavigationDelegate: delegate];
        }
    }

    pub fn forget(webview: &wry::WebView) {
        PAGES.with(|pages| pages.borrow_mut().remove(&key(webview)));
    }

    unsafe fn text(string: *mut AnyObject) -> Option<String> {
        if string.is_null() {
            return None;
        }
        let utf8: *const c_char = unsafe { msg_send![string, UTF8String] };
        (!utf8.is_null()).then(|| unsafe { CStr::from_ptr(utf8) }.to_string_lossy().into_owned())
    }

    unsafe extern "C-unwind" fn did_fail(
        _this: *mut AnyObject,
        _cmd: Sel,
        webview: *mut AnyObject,
        _navigation: *mut AnyObject,
        error: *mut AnyObject,
    ) {
        let Some((id, events)) = PAGES.with(|pages| pages.borrow().get(&(webview as usize)).cloned()) else {
            return;
        };
        if error.is_null() {
            return;
        }
        // SAFETY: the NSError and WKWebView WebKit passes the delegate.
        let (domain, code, url) = unsafe {
            let domain: *mut AnyObject = msg_send![error, domain];
            let code: isize = msg_send![error, code];
            let info: *mut AnyObject = msg_send![error, userInfo];
            let key = objc2_foundation::NSString::from_str("NSErrorFailingURLStringKey");
            let failing: *mut AnyObject = if info.is_null() {
                std::ptr::null_mut()
            } else {
                msg_send![info, objectForKey: &*key]
            };
            let url = text(failing).or_else(|| {
                let current: *mut AnyObject = msg_send![webview, URL];
                if current.is_null() {
                    return None;
                }
                text(msg_send![current, absoluteString])
            });
            (text(domain).unwrap_or_default(), code as i64, url.unwrap_or_default())
        };
        if let Some((code, description)) = super::super::webkit_error(&domain, code) {
            let _ = events.try_send((
                id,
                PageEvent::LoadFailed {
                    url,
                    code,
                    description: description.into(),
                },
            ));
        }
    }
}

#[cfg(target_os = "windows")]
mod failures {
    use super::{PageEvent, PageId};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_WEB_ERROR_STATUS, ICoreWebView2NavigationCompletedEventArgs2,
    };
    use webview2_com::NavigationCompletedEventHandler;
    use windows::core::{BOOL, Interface as _, PWSTR};
    use wry::WebViewExtWindows as _;

    /// `NavigationCompleted` with `IsSuccess` false, beside wry's own handler of it.
    pub fn watch(webview: &wry::WebView, id: PageId, events: async_channel::Sender<(PageId, PageEvent)>) {
        let core = webview.webview();
        let handler = NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
            let (Some(sender), Some(args)) = (sender, args) else {
                return Ok(());
            };
            let mut success = BOOL::default();
            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
            let mut http = 0;
            // SAFETY: COM calls on the event's own arguments, on the UI thread.
            unsafe {
                args.IsSuccess(&mut success)?;
                if success.as_bool() {
                    return Ok(());
                }
                args.WebErrorStatus(&mut status)?;
                if let Ok(args) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
                    let _ = args.HttpStatusCode(&mut http);
                }
            }
            let Some((code, description)) = super::super::webview2_error(status.0, http) else {
                return Ok(());
            };
            let mut uri = PWSTR::null();
            // SAFETY: as above; the URI is ours to free.
            let url = unsafe { sender.Source(&mut uri) }
                .map(|()| webview2_com::take_pwstr(uri))
                .unwrap_or_default();
            let _ = events.try_send((
                id,
                PageEvent::LoadFailed {
                    url,
                    code,
                    description: description.into(),
                },
            ));
            Ok(())
        }));
        let mut token = 0i64;
        // SAFETY: as above.
        let _ = unsafe { core.add_NavigationCompleted(&handler, &mut token) };
    }

    pub fn forget(_: &wry::WebView) {}
}
