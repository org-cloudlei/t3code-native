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
    /// Only WebKitGTK reports these: wry gives WKWebView and WebView2 no failed-load callback.
    #[cfg_attr(any(target_os = "macos", target_os = "windows"), allow(dead_code))]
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
    /// A [`PageCommand::Capture`]'s PNG of what the page shows, or why there is none.
    Captured { id: u64, png: Result<Vec<u8>, String> },
    /// What a [`PageCommand::Call`] returned (`null` when it threw).
    Returned { id: u64, value: serde_json::Value },
    /// The page drew something new, while frames are watched ([`PageCommand::WatchFrames`]).
    Painted,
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
    /// A PNG of the page's viewport, answered by [`PageEvent::Captured`].
    Capture(u64),
    /// Calls `window.__t3Pick[name](...args)`, answered by [`PageEvent::Returned`].
    Call {
        id: u64,
        name: &'static str,
        args: serde_json::Value,
    },
    /// Whether the page reports [`PageEvent::Painted`].
    WatchFrames(bool),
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
    // A macOS page is a native view GPUI lays out itself; child-window pages are placed by hand.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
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

    #[cfg_attr(target_os = "macos", allow(dead_code))]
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
  // Annotating (`PickPreload.ts`): the app draws the overlay over a captured frame and asks the
  // page what lies under the pointer, by handles into `picked`.
  const picked = [];
  const handleOf = (element) => {
    let index = picked.indexOf(element);
    if (index < 0) { picked.push(element); index = picked.length - 1; }
    return index;
  };
  const pickAt = (root, x, y) => {
    for (const candidate of root.elementsFromPoint(x, y)) {
      if (!root.contains(candidate) || candidate === document.documentElement || candidate === document.body) continue;
      const inner = candidate.shadowRoot && pickAt(candidate.shadowRoot, x, y);
      return inner || candidate;
    }
    return null;
  };
  const rectOf = (element) => {
    const rect = element.getBoundingClientRect();
    return { x: rect.left, y: rect.top, width: rect.width, height: rect.height };
  };
  const visibleRect = (element) => {
    const rect = element.getBoundingClientRect();
    let left = Math.max(0, rect.left), top = Math.max(0, rect.top);
    let right = Math.min(document.documentElement.clientWidth, rect.right);
    let bottom = Math.min(document.documentElement.clientHeight, rect.bottom);
    if (getComputedStyle(element).position !== "fixed") {
      for (let ancestor = element.parentElement; ancestor; ancestor = ancestor.parentElement) {
        if (ancestor === document.body || ancestor === document.documentElement) break;
        const style = getComputedStyle(ancestor);
        const bounds = ancestor.getBoundingClientRect();
        const clipLeft = bounds.left + ancestor.clientLeft, clipTop = bounds.top + ancestor.clientTop;
        if (style.overflowX !== "visible") { left = Math.max(left, clipLeft); right = Math.min(right, clipLeft + ancestor.clientWidth); }
        if (style.overflowY !== "visible") { top = Math.max(top, clipTop); bottom = Math.min(bottom, clipTop + ancestor.clientHeight); }
      }
    }
    return { x: left, y: top, width: Math.max(0, right - left), height: Math.max(0, bottom - top) };
  };
  const describe = (element) => {
    const id = element.id ? `#${element.id}` : "";
    const classes = typeof element.className === "string"
      ? element.className.trim().split(/\s+/).filter(Boolean).slice(0, 2).map((name) => `.${name}`).join("") : "";
    return `${element.tagName.toLowerCase()}${id}${classes}`;
  };
  const report = (element) => element && element.isConnected
    ? { handle: handleOf(element), label: describe(element), visible: visibleRect(element), rect: rectOf(element) } : null;
  // react-grab's selector: a unique id or test attribute, else the nth-child path.
  const escape = (value) => (window.CSS && CSS.escape ? CSS.escape(value) : value.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`));
  const unique = (element, selector) => {
    try { const found = element.ownerDocument.querySelectorAll(selector); return found.length === 1 && found[0] === element; } catch { return false; }
  };
  const selectorOf = (element) => {
    if (element.id && unique(element, `#${escape(element.id)}`)) return `#${escape(element.id)}`;
    for (const name of ["data-testid", "data-test-id", "data-test", "data-cy", "data-qa", "aria-label", "role", "name", "title", "alt"]) {
      const value = element.getAttribute(name);
      if (!value || value.length > 120) continue;
      const attribute = `[${name}=${JSON.stringify(value)}]`;
      if (unique(element, attribute)) return attribute;
      if (unique(element, `${element.tagName.toLowerCase()}${attribute}`)) return `${element.tagName.toLowerCase()}${attribute}`;
    }
    const parts = [];
    const body = element.ownerDocument.body || element.ownerDocument.documentElement;
    for (let node = element; node; ) {
      if (node.id) { parts.unshift(`#${escape(node.id)}`); break; }
      const parent = node.parentElement;
      if (!parent) { parts.unshift(node.tagName.toLowerCase()); break; }
      parts.unshift(`${node.tagName.toLowerCase()}:nth-child(${Array.from(parent.children).indexOf(node) + 1})`);
      if (parent === body) { parts.unshift(body.tagName.toLowerCase()); break; }
      node = parent;
    }
    return parts.join(" > ");
  };
  const componentOf = (element) => {
    const key = Object.keys(element).find((name) => name.startsWith("__reactFiber$") || name.startsWith("__reactInternalInstance$"));
    for (let fiber = key ? element[key] : null; fiber; fiber = fiber.return) {
      const type = fiber.type;
      if (typeof type === "function" || (type && typeof type === "object")) {
        const name = type.displayName || type.name || (type.render && (type.render.displayName || type.render.name));
        if (name) return name;
      }
    }
    return null;
  };
  // react-grab's styles: what the element's computed style changes from its tag's defaults.
  const styleProperties = ["display", "position", "top", "right", "bottom", "left", "z-index", "width", "height",
    "min-width", "min-height", "max-width", "max-height", "margin", "padding", "gap", "flex-direction", "flex-wrap",
    "justify-content", "align-items", "grid-template-columns", "grid-template-rows", "overflow", "color",
    "background-color", "background-image", "border-width", "border-style", "border-color", "border-radius",
    "box-shadow", "opacity", "font-family", "font-size", "font-weight", "line-height", "letter-spacing",
    "text-align", "text-decoration-line", "text-transform", "white-space", "cursor", "transform", "transition"];
  let defaultsFrame = null;
  const defaults = new Map();
  const defaultsFor = (tag) => {
    if (defaults.has(tag)) return defaults.get(tag);
    if (!defaultsFrame) {
      defaultsFrame = document.createElement("iframe");
      defaultsFrame.style.cssText = "position:fixed;left:-9999px;width:0;height:0;border:none;visibility:hidden;";
      document.documentElement.appendChild(defaultsFrame);
    }
    const doc = defaultsFrame.contentDocument;
    const probe = doc.createElement(tag);
    doc.body.appendChild(probe);
    const style = defaultsFrame.contentWindow.getComputedStyle(probe);
    const values = new Map(styleProperties.map((name) => [name, style.getPropertyValue(name)]));
    probe.remove();
    defaults.set(tag, values);
    return values;
  };
  const stylesOf = (element) => {
    const base = defaultsFor(element.tagName.toLowerCase());
    const style = getComputedStyle(element);
    const lines = [];
    for (const name of styleProperties) {
      const value = style.getPropertyValue(name);
      if (value && value !== base.get(name)) lines.push(`${name}: ${value};`);
    }
    const className = element.getAttribute("class")?.trim();
    const text = lines.join("\n");
    return className ? (text ? `className: ${className}\n\n${text}` : `className: ${className}`) : text;
  };
  const details = (element) => {
    const base = { pageUrl: location.href, tagName: element.tagName.toLowerCase() };
    try {
      return { ...base, selector: selectorOf(element), htmlPreview: element.outerHTML.slice(0, 500),
        componentName: componentOf(element), styles: stylesOf(element) };
    } catch {
      return { ...base, selector: null, htmlPreview: element.outerHTML.slice(0, 500), componentName: null, styles: "" };
    }
  };
  const within = (x, y, width, height) => Array.from(document.querySelectorAll("body *"))
    .map((element) => ({ element, rect: element.getBoundingClientRect() }))
    .filter(({ element, rect }) => {
      if (rect.width < 2 || rect.height < 2) return false;
      if (rect.right < x || rect.left > x + width || rect.bottom < y || rect.top > y + height) return false;
      const centerX = rect.left + rect.width / 2, centerY = rect.top + rect.height / 2;
      return centerX >= x && centerX <= x + width && centerY >= y && centerY <= y + height &&
        (element.children.length === 0 || element instanceof HTMLButtonElement || element instanceof HTMLAnchorElement ||
          element.getAttribute("role") === "button");
    })
    .sort((a, b) => a.rect.width * a.rect.height - b.rect.width * b.rect.height)
    .slice(0, 20)
    .map(({ element }) => report(element));
  window.__t3Pick = {
    begin: () => {
      picked.length = 0;
      return { width: document.documentElement.clientWidth, height: document.documentElement.clientHeight,
        innerWidth, innerHeight, url: location.href, title: document.title || "" };
    },
    at: (x, y) => report(pickAt(document, x, y)),
    within,
    details: (handles) => handles.map((handle) => (picked[handle] ? details(picked[handle]) : null)),
    end: () => { picked.length = 0; defaultsFrame?.remove(); defaultsFrame = null; defaults.clear(); },
  };
  window.__t3Call = (id, name, args) => {
    let value = null;
    try { value = window.__t3Pick[name](...args) ?? null; } catch {}
    post({ type: "result", id, value });
  };

  // What the separate preview window mirrors: a frame after anything that can change the page.
  let watching = false, queued = false;
  const painted = () => {
    if (!watching || queued) return;
    queued = true;
    setTimeout(() => { queued = false; post({ type: "painted" }); }, 16);
  };
  const observer = new MutationObserver(painted);
  const paintEvents = ["scroll", "resize", "input", "pointerdown", "pointerup", "keydown", "load",
    "animationstart", "animationiteration", "transitionrun", "transitionend"];
  window.__t3Frames = (on) => {
    if (on === watching) return;
    watching = on;
    if (on) {
      observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
      for (const type of paintEvents) addEventListener(type, painted, { capture: true, passive: true });
      painted();
    } else {
      observer.disconnect();
      for (const type of paintEvents) removeEventListener(type, painted, { capture: true });
    }
  };
})();"#;

/// RGBA pixels as a PNG.
pub fn encode_png(rgba: Vec<u8>, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "The capture's pixels don't fit its size.".to_owned())?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(png)
}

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
        "painted" => PageEvent::Painted,
        "result" => PageEvent::Returned {
            id: value.get("id").and_then(|v| v.as_u64())?,
            value: value.get("value").cloned().unwrap_or_default(),
        },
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
        PageCommand::Call { id, name, args } => format!(
            "window.__t3Call && window.__t3Call({id}, {}, {})",
            serde_json::Value::String((*name).to_owned()),
            if args.is_array() { args.clone() } else { serde_json::json!([]) }
        ),
        PageCommand::WatchFrames(on) => format!("window.__t3Frames && window.__t3Frames({on})"),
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
        assert_eq!(parse_message(r#"{"type":"painted"}"#), Some(PageEvent::Painted));
        assert_eq!(
            parse_message(r#"{"type":"result","id":7,"value":{"handle":1}}"#),
            Some(PageEvent::Returned {
                id: 7,
                value: serde_json::json!({"handle": 1})
            })
        );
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
        let call = script_for(&PageCommand::Call {
            id: 3,
            name: "at",
            args: serde_json::json!([10, 20]),
        })
        .unwrap();
        assert_eq!(call, r#"window.__t3Call && window.__t3Call(3, "at", [10,20])"#);
    }
}
