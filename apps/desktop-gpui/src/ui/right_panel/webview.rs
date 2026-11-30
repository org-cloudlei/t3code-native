//! The Browser surface's page: a platform web view in the GPUI window, standing in for
//! Electron's `<webview>` guest (`apps/desktop/src/preview/Manager.ts`). On macOS the page is a
//! GPUI native view (WKWebView), so GPUI content painted after it draws over it. On Linux
//! (WebKitGTK on X11) and Windows (WebView2) it is a child window over the GPUI content, so
//! GPUI can't draw over it ([`DRAWS_OVER_PAGE`]); the surface hides the page under its menus.
//!
//! Everything a page reports arrives as a [`PageEvent`] on one channel. The page script
//! ([`PAGE_SCRIPT`]) gives every platform the same URL, favicon, find and shortcut reports.

// A build that can't show pages still compiles the page protocol, unused.
#![cfg_attr(
    not(any(target_os = "macos", target_os = "windows", feature = "linux-webview")),
    allow(dead_code)
)]

use gpui_kit::*;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

#[cfg(all(target_os = "linux", feature = "linux-webview"))]
#[path = "webview/linux.rs"]
mod backend;
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[path = "webview/native.rs"]
mod backend;
#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", feature = "linux-webview")
)))]
#[path = "webview/none.rs"]
mod backend;

pub type PageId = u64;

/// Whether GPUI content painted after the page shows over it, as DOM over a `<webview>` does.
pub const DRAWS_OVER_PAGE: bool = cfg!(target_os = "macos");

/// How a page starts.
#[derive(Clone, Debug, Default)]
pub struct PageOptions {
    pub url: Option<String>,
    /// Where the profile keeps cookies and storage; `None` with `incognito` keeps nothing.
    pub data_dir: Option<PathBuf>,
    pub incognito: bool,
    pub zoom: f64,
}

/// What a page asks of the app, or tells it.
#[derive(Clone, Debug, PartialEq)]
pub enum PageEvent {
    Url(String),
    Title(String),
    Loading(bool),
    History {
        back: bool,
        forward: bool,
    },
    /// A main-frame load that failed, as Chromium names its errors where the platform says why.
    LoadFailed {
        url: String,
        code: i32,
        description: String,
    },
    /// A 32px PNG of the page's icon, for the page at `page_url`.
    Favicon {
        page_url: String,
        png: Vec<u8>,
    },
    Find {
        active: u32,
        matches: u32,
    },
    /// A forwarded chord (`PREVIEW_FORWARDED_COMMANDS`), as GPUI writes keystrokes.
    Shortcut(String),
    /// `window.open` or a link with a new-tab target.
    OpenTab(String),
    /// A press in the page: it holds the keyboard now.
    Focused,
    /// The page's window moved off GPUI content (hidden, or cut out); the window must draw
    /// that content again.
    Exposed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PageCommand {
    Navigate(String),
    Back,
    Forward,
    Reload,
    HardReload,
    Stop,
    Zoom(f64),
    Find {
        query: String,
        forward: bool,
        new_session: bool,
    },
    StopFind,
    /// Takes the keyboard back for the app's own window.
    Blur,
    DevTools,
    ClearData,
    /// `prefers-color-scheme`: `None` follows the system.
    ColorScheme(Option<bool>),
}

/// The pages of the window and the channel their events arrive on.
pub struct WebViews {
    backend: Option<backend::Backend>,
    error: Option<String>,
    events: async_channel::Sender<(PageId, PageEvent)>,
    next: PageId,
}

impl WebViews {
    pub fn new() -> (Self, async_channel::Receiver<(PageId, PageEvent)>) {
        let (events, receiver) = async_channel::unbounded();
        (
            Self {
                backend: None,
                error: None,
                events,
                next: 1,
            },
            receiver,
        )
    }

    /// Why this build can't show pages, if it can't.
    pub fn unavailable() -> Option<&'static str> {
        backend::UNAVAILABLE
    }

    /// Why the last page could not be made, such as a Wayland display or a missing library.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// A page in `window`, off screen until its [`Page::element`] is painted.
    pub fn create(&mut self, options: PageOptions, window: &mut Window, cx: &mut App) -> Option<Page> {
        if self.backend.is_none() && self.error.is_none() {
            match backend::Backend::start(self.events.clone()) {
                Ok(backend) => self.backend = Some(backend),
                Err(error) => self.error = Some(error),
            }
        }
        let backend = self.backend.as_mut()?;
        let id = self.next;
        self.next += 1;
        match backend.create(id, options, window, cx) {
            Ok(native) => Some(Page(Rc::new(PageInner {
                id,
                native,
                placed: Cell::new(None),
                shown: Cell::new(false),
                focused: Cell::new(false),
            }))),
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
}

struct PageInner {
    id: PageId,
    native: backend::NativePage,
    placed: Cell<Option<Bounds<Pixels>>>,
    shown: Cell<bool>,
    focused: Cell<bool>,
}

/// One page. Dropping the last clone closes it.
#[derive(Clone)]
pub struct Page(Rc<PageInner>);

impl Page {
    pub fn id(&self) -> PageId {
        self.0.id
    }

    pub fn send(&self, command: PageCommand) {
        if command == PageCommand::Blur && !self.0.focused.replace(false) {
            return;
        }
        self.0.native.send(command);
    }

    /// Gives the page the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.0.focused.set(true);
        self.0.native.focus(window, cx);
    }

    /// The page took the keyboard itself, by a press in it.
    pub fn note_focused(&self) {
        self.0.focused.set(true);
    }

    /// Takes the page off screen, as a tab that isn't showing.
    pub fn hide(&self) {
        if self.0.shown.replace(false) {
            self.send(PageCommand::Blur);
            self.0.native.set_visible(false);
        }
    }

    fn place(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            self.hide();
            return;
        }
        let moved = self.0.placed.replace(Some(bounds)) != Some(bounds);
        if moved || !self.0.shown.get() {
            self.0
                .native
                .set_bounds(bounds.to_device_pixels(window.scale_factor()));
        }
        if !self.0.shown.replace(true) {
            self.0.native.set_visible(true);
        }
    }

    /// Where the page shows: it fills its parent while painted. A press on the window's own
    /// content takes the keyboard back from the page.
    pub fn element(&self) -> AnyElement {
        let pressed = self.clone();
        let blur = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let page = pressed.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
                    if phase == DispatchPhase::Capture {
                        page.send(PageCommand::Blur);
                    }
                });
            },
        )
        .absolute()
        .size_0();
        div()
            .relative()
            .size_full()
            .child(self.0.native.element(self.clone()))
            .child(blur)
            .into_any_element()
    }
}


/// Injected into every page at document start. It reports what the platform views don't report
/// alike: the URL after history changes, the icon, find matches, and the app's chords.
pub const PAGE_SCRIPT: &str = r#"(() => {
  if (window.top !== window || window.__t3Page) return;
  const post = (message) => { try { window.ipc.postMessage(JSON.stringify(message)); } catch {} };
  window.__t3Page = true;
  let lastUrl = "";
  const reportUrl = () => {
    if (location.href !== lastUrl) { lastUrl = location.href; post({ type: "url", url: lastUrl }); }
  };
  for (const name of ["pushState", "replaceState"]) {
    const original = history[name];
    history[name] = function (...args) { const result = original.apply(this, args); reportUrl(); return result; };
  }
  addEventListener("popstate", reportUrl);
  addEventListener("hashchange", reportUrl);
  addEventListener("pointerdown", () => post({ type: "focus" }), true);

  // FaviconCapture.ts: an http(s) or data icon, at most 100 KB, never SVG, drawn into 32px.
  let iconFor = "";
  const captureIcon = async () => {
    if (iconFor === location.href) return;
    iconFor = location.href;
    const links = [...document.querySelectorAll('link[rel~="icon"], link[rel="shortcut icon"]')];
    const candidates = links.map((link) => link.href).filter(Boolean);
    candidates.push(new URL("/favicon.ico", location.href).href);
    for (const href of candidates.slice(0, 8)) {
      try {
        const url = new URL(href);
        if (!["http:", "https:", "data:"].includes(url.protocol)) continue;
        const response = await fetch(href, {
          credentials: url.origin === location.origin ? "include" : "omit", redirect: "error",
        });
        const type = (response.headers.get("content-type") || "").toLowerCase();
        if (!response.ok || !type.startsWith("image/") || type.includes("svg")) continue;
        const blob = await response.blob();
        if (blob.size > 100 * 1024) continue;
        const bitmap = await createImageBitmap(blob);
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 32;
        const scale = Math.min(32 / bitmap.width, 32 / bitmap.height);
        const width = bitmap.width * scale, height = bitmap.height * scale;
        canvas.getContext("2d").drawImage(bitmap, (32 - width) / 2, (32 - height) / 2, width, height);
        post({ type: "favicon", pageUrl: location.href, dataUrl: canvas.toDataURL("image/png") });
        return;
      } catch {}
    }
  };
  addEventListener("load", () => { reportUrl(); captureIcon(); });

  // Find on page: Chromium's `findInPage` counts and steps through matches.
  const find = { query: "", matches: 0, active: 0 };
  const countMatches = (query) => {
    const needle = query.toLowerCase();
    let count = 0;
    const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT, {
      acceptNode: (node) => {
        const parent = node.parentElement;
        if (!parent || ["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE"].includes(parent.tagName)) return NodeFilter.FILTER_REJECT;
        return parent.getClientRects().length ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
      },
    });
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const text = node.data.toLowerCase();
      for (let at = text.indexOf(needle); at >= 0; at = text.indexOf(needle, at + needle.length)) count++;
    }
    return count;
  };
  window.__t3Find = (query, forward, newSession) => {
    if (newSession || query !== find.query) {
      find.query = query;
      find.matches = countMatches(query);
      find.active = 0;
      getSelection()?.removeAllRanges();
    }
    if (find.matches > 0 && window.find(query, false, !forward, true)) {
      find.active = forward ? (find.active % find.matches) + 1 : ((find.active - 2 + find.matches) % find.matches) + 1;
    }
    post({ type: "find", active: find.active, matches: find.matches });
  };
  window.__t3StopFind = () => { find.query = ""; getSelection()?.removeAllRanges(); };

  // The chords `PREVIEW_FORWARDED_COMMANDS` take from a focused page. Find and zoom reach the
  // page first; the rest go straight to the app.
  const mac = navigator.platform.startsWith("Mac");
  const pageFirst = new Set(["f", "=", "+", "-", "0"]);
  const forwarded = new Set(["b", "t", "w", "l", "r"]);
  const chord = (event) => {
    const mod = mac ? event.metaKey : event.ctrlKey;
    const key = event.key.length === 1 ? event.key.toLowerCase() : event.key.toLowerCase();
    if (key === "f6") return [event.shiftKey ? "shift-" : "", mod ? (mac ? "cmd-" : "ctrl-") : "", "f6"].join("");
    if (!mod) return null;
    if (!(forwarded.has(key) || pageFirst.has(key)) && !(event.altKey && (key === "b" || key === "e"))) return null;
    if (key === "t" && event.shiftKey) return (mac ? "cmd" : "ctrl") + "-shift-t";
    return [mac ? "cmd" : "ctrl", event.altKey ? "alt" : null, event.shiftKey && key !== "+" ? "shift" : null, key]
      .filter(Boolean).join("-");
  };
  const send = (event, keystroke) => { event.preventDefault(); event.stopPropagation(); post({ type: "shortcut", keystroke }); };
  addEventListener("keydown", (event) => {
    const keystroke = chord(event);
    if (keystroke && !pageFirst.has(event.key.toLowerCase())) send(event, keystroke);
  }, true);
  addEventListener("keydown", (event) => {
    const keystroke = chord(event);
    if (keystroke && pageFirst.has(event.key.toLowerCase()) && !event.defaultPrevented) send(event, keystroke);
  });
})();"#;

/// The script's messages, as [`PageEvent`]s.
pub fn parse_message(body: &str) -> Option<PageEvent> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    let count = |key: &str| value.get(key).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    Some(match value.get("type")?.as_str()? {
        "url" => PageEvent::Url(text("url")?),
        "focus" => PageEvent::Focused,
        "find" => PageEvent::Find {
            active: count("active"),
            matches: count("matches"),
        },
        "shortcut" => PageEvent::Shortcut(text("keystroke")?),
        "favicon" => {
            use base64::Engine as _;
            let data = text("dataUrl")?;
            let encoded = data.strip_prefix("data:image/png;base64,")?;
            let png = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()?;
            PageEvent::Favicon {
                page_url: text("pageUrl")?,
                png,
            }
        }
        _ => return None,
    })
}

/// The script calls for a command that runs in the page.
pub fn script_for(command: &PageCommand) -> Option<String> {
    Some(match command {
        PageCommand::Stop => "window.stop()".into(),
        PageCommand::Find {
            query,
            forward,
            new_session,
        } => format!(
            "window.__t3Find && window.__t3Find({}, {forward}, {new_session})",
            serde_json::Value::String(query.clone())
        ),
        PageCommand::StopFind => "window.__t3StopFind && window.__t3StopFind()".into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{PageCommand, PageEvent, parse_message, script_for};

    #[test]
    fn page_messages_become_events() {
        assert_eq!(
            parse_message(r#"{"type":"url","url":"http://localhost:5173/a"}"#),
            Some(PageEvent::Url("http://localhost:5173/a".into()))
        );
        assert_eq!(
            parse_message(r#"{"type":"find","active":2,"matches":5}"#),
            Some(PageEvent::Find {
                active: 2,
                matches: 5
            })
        );
        assert_eq!(
            parse_message(r#"{"type":"shortcut","keystroke":"ctrl-l"}"#),
            Some(PageEvent::Shortcut("ctrl-l".into()))
        );
        let icon = parse_message(
            r#"{"type":"favicon","pageUrl":"http://a/","dataUrl":"data:image/png;base64,iVBORw=="}"#,
        );
        assert!(matches!(icon, Some(PageEvent::Favicon { png, .. }) if png.starts_with(&[0x89, b'P'])));
        assert_eq!(parse_message(r#"{"type":"favicon","dataUrl":"data:image/svg+xml,"}"#), None);
        assert_eq!(parse_message("not json"), None);
    }

    #[test]
    fn find_escapes_its_query() {
        let script = script_for(&PageCommand::Find {
            query: "a\"b".into(),
            forward: false,
            new_session: true,
        })
        .unwrap();
        assert!(script.contains(r#""a\"b", false, true"#));
    }
}
