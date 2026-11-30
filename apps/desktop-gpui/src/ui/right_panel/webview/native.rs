//! WKWebView (macOS) and WebView2 (Windows) through wry, on the UI thread. On macOS the page is
//! a GPUI `NativeView`, which GPUI frames, hides when unpainted, stacks under later content and
//! gives the keyboard; on Windows it is a child window of the GPUI window, over GPUI's content.

use super::{
    PAGE_SCRIPT, Page, PageCommand, PageEvent, PageId, PageOptions, parse_message, script_for,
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
            PageCommand::Stop | PageCommand::Find { .. } | PageCommand::StopFind => {}
        }
        self.history();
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
