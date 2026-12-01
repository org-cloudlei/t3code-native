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
    /// A [`PageCommand::Capture`]'s PNG of what the page shows, or why there is none.
    Captured { id: u64, png: Result<Vec<u8>, String> },
    /// What a [`PageCommand::Call`] returned (`null` when it threw).
    Returned { id: u64, value: serde_json::Value },
    /// The page drew something new, while frames are watched ([`PageCommand::WatchFrames`]).
    Painted,
    /// A press while the page records (`DesktopPreviewRecordingInput`), for the overlays.
    RecordingInput(serde_json::Value),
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
    /// While recording, the page draws its own cursor and reports presses: whether key and
    /// mouse presses show (`RecordingInputOptions`), or `None` once it stops.
    Recording(Option<(bool, bool)>),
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

    /// The page while an overlay draws a capture of it in its place: still laid out at its size and
    /// drawing, so it can scroll, restyle and be captured again, but out of sight. A native view
    /// (macOS) sits under the overlay; a child window moves past the window's left edge.
    pub fn parked_element(&self) -> AnyElement {
        if DRAWS_OVER_PAGE {
            return self.element();
        }
        let page = self.clone();
        canvas(move |bounds, window, _| page.park(bounds, window), |_, _, _, _| {})
            .size_full()
            .into_any_element()
    }

    fn park(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let origin = point(-bounds.size.width - px(64.), bounds.origin.y);
        self.place(Bounds { origin, size: bounds.size }, window);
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


/// react-grab's `getElementContext` (`scripts/sync-react-grab.mjs`), which Electron's preload
/// puts in every page's world at document start, before React loads, so its hook sees React's
/// renderers. Injected before [`PAGE_SCRIPT`].
pub const ELEMENT_CONTEXT_SCRIPT: &str = include_str!("../../../assets/page/element-context.js");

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
  // `captureElement`: react-grab's context (`ELEMENT_CONTEXT_SCRIPT`), bounded so a stalled
  // lookup can't hold the submit, else what the element says of itself.
  const settle = (promise, millis) => new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), millis);
    Promise.resolve(promise).then((value) => { clearTimeout(timer); resolve(value); }, () => { clearTimeout(timer); resolve(null); });
  });
  const pageString = (source, key) => (source && typeof source[key] === "string" ? source[key] : null);
  const pageNumber = (source, key) => (source && typeof source[key] === "number" && Number.isFinite(source[key]) ? source[key] : null);
  const stackFrame = (frame) => ({ functionName: pageString(frame, "functionName"), fileName: pageString(frame, "fileName"),
    lineNumber: pageNumber(frame, "lineNumber"), columnNumber: pageNumber(frame, "columnNumber") });
  const details = async (element) => {
    const base = { pageUrl: location.href, tagName: element.tagName.toLowerCase() };
    try {
      const context = window.__t3ElementContext ? await settle(window.__t3ElementContext(element), 5000) : null;
      if (context && typeof context === "object") {
        const stack = Array.isArray(context.stack) ? context.stack.map(stackFrame) : [];
        return { ...base, selector: pageString(context, "selector"), htmlPreview: pageString(context, "htmlPreview") ?? "",
          componentName: pageString(context, "componentName"), stack, styles: pageString(context, "styles") ?? "" };
      }
    } catch {}
    const html = element.outerHTML;
    const before = html.charCodeAt(499), after = html.charCodeAt(500);
    const splitPair = before >= 0xd800 && before <= 0xdbff && after >= 0xdc00 && after <= 0xdfff;
    return { ...base, selector: null, htmlPreview: html.slice(0, splitPair ? 499 : 500), componentName: null, stack: [], styles: "" };
  };
  // `setStyleForSelected`: inline `!important` values over each element's own, put back as
  // they were when the session ends or the element is dropped.
  const baselines = new Map();
  const restore = (element) => {
    const saved = baselines.get(element);
    if (!saved) return;
    for (const [property, baseline] of saved) {
      if (baseline) element.style.setProperty(property, baseline); else element.style.removeProperty(property);
    }
    baselines.delete(element);
  };
  const restoreAll = () => { for (const element of Array.from(baselines.keys())) restore(element); };
  const styled = (element) => element instanceof HTMLElement || element instanceof SVGElement;
  const style = (handles, property, value) => handles.map((handle) => {
    const element = picked[handle];
    if (!element || !styled(element)) return null;
    let saved = baselines.get(element);
    if (!saved) { saved = new Map(); baselines.set(element, saved); }
    if (!saved.has(property)) saved.set(property, element.style.getPropertyValue(property));
    const previous = getComputedStyle(element).getPropertyValue(property).trim();
    element.style.setProperty(property, value, "important");
    return previous;
  });
  // `syncStyleControls`: what the style editor's fields start from.
  const computed = (handle) => {
    const element = picked[handle];
    if (!element || !element.isConnected) return null;
    const style = getComputedStyle(element);
    const rect = element.getBoundingClientRect();
    return { width: rect.width, height: rect.height, fontSize: style.fontSize, fontWeight: style.fontWeight,
      lineHeight: style.lineHeight, fontFamily: style.fontFamily, color: style.color, backgroundColor: style.backgroundColor,
      borderColor: style.borderColor, opacity: style.opacity, borderRadius: style.borderRadius, borderWidth: style.borderWidth,
      padding: style.padding, margin: style.margin, gap: style.gap };
  };
  // The wheel over the overlay scrolls what is under the pointer, as it would the page itself.
  const scrollAt = (x, y, dx, dy) => {
    const canScroll = (element, horizontal) => {
      const style = getComputedStyle(element);
      const overflow = horizontal ? style.overflowX : style.overflowY;
      const room = horizontal ? element.scrollWidth > element.clientWidth : element.scrollHeight > element.clientHeight;
      return room && (overflow === "auto" || overflow === "scroll" || overflow === "overlay");
    };
    let target = null;
    for (let element = pickAt(document, x, y); element && element !== document.body && element !== document.documentElement; element = element.parentElement) {
      if ((dx && canScroll(element, true)) || (dy && canScroll(element, false))) { target = element; break; }
    }
    (target || document.scrollingElement || document.documentElement).scrollBy({ left: dx, top: dy, behavior: "instant" });
    return true;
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
      restoreAll();
      picked.length = 0;
      return { width: document.documentElement.clientWidth, height: document.documentElement.clientHeight,
        innerWidth, innerHeight, url: location.href, title: document.title || "" };
    },
    at: (x, y) => report(pickAt(document, x, y)),
    within,
    rects: (handles) => handles.map((handle) => report(picked[handle])),
    details: (handles) => Promise.all(handles.map((handle) => (picked[handle] ? details(picked[handle]) : null))),
    style,
    computed,
    restore: (handle) => { if (picked[handle]) restore(picked[handle]); return true; },
    scroll: scrollAt,
    end: () => { restoreAll(); picked.length = 0; },
  };
  window.__t3Call = (id, name, args) => {
    let value = null;
    try { value = window.__t3Pick[name](...args); } catch {}
    Promise.resolve(value).then((value) => post({ type: "result", id, value: value ?? null }), () => post({ type: "result", id, value: null }));
  };

  // RecordingCursor.ts: a capture never shows the system's cursor, so a recording page draws
  // its own, in the top layer, and reports presses for the key and mouse overlays.
  const recordingKeyLabel = (input, isMac) => {
    if (["Dead", "Process", "Unidentified", ""].includes(input.key)) return null;
    const modifiers = [
      input.ctrlKey || input.key === "Control" ? (isMac ? "⌃" : "Ctrl") : null,
      input.altKey || input.key === "Alt" ? (isMac ? "⌥" : "Alt") : null,
      input.shiftKey || input.key === "Shift" ? (isMac ? "⇧" : "Shift") : null,
      input.metaKey || input.key === "Meta" ? (isMac ? "⌘" : "Win") : null,
    ].filter((value) => value !== null);
    const labels = { Enter: "↵", Tab: "⇥", Backspace: "⌫", Delete: "⌦", Escape: "Esc", ArrowUp: "↑",
      ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→", " ": "Space", Space: "Space" };
    if (!["Control", "Alt", "Shift", "Meta"].includes(input.key)) {
      modifiers.push(labels[input.key] ?? (input.key.length === 1 ? input.key.toUpperCase() : input.key));
    }
    return modifiers.join(isMac ? "" : " + ");
  };
  const recordingKeysAreSensitive = () => {
    let element = document.activeElement;
    while (element?.shadowRoot?.activeElement) element = element.shadowRoot.activeElement;
    return element?.tagName === "IFRAME" || element?.tagName.includes("-") === true ||
      element?.getAttribute("type")?.toLowerCase() === "password";
  };
  const installRecording = (options) => {
    const emit = (input) => post({ type: "recording", input });
    const style = document.createElement("style");
    style.textContent = "html, html * { cursor: none !important; } [data-t3code-recording-cursor]::backdrop { display: none !important; }";
    const cursor = document.createElement("div");
    cursor.setAttribute("aria-hidden", "true");
    cursor.setAttribute("data-t3code-recording-cursor", "");
    cursor.popover = "manual";
    cursor.style.cssText = "all:initial;margin:0;padding:0;border:0;background:transparent;overflow:visible;inset:auto;animation:none;transition:none;" +
      "position:fixed;left:0;top:0;width:16px;height:24px;pointer-events:none;z-index:2147483647;display:none;";
    cursor.innerHTML = '<svg xmlns="http://www.w3.org/2000/svg" width="16" height="24" viewBox="0 0 16 24"><path d="M1 1v18l4-4 4 8 3-1.5-4-8H15Z" fill="black" stroke="white" stroke-width="1.5" stroke-linejoin="round"/></svg>';
    document.documentElement.append(style, cursor);
    const raise = () => {
      if (!cursor.isConnected || typeof cursor.showPopover !== "function") return;
      if (cursor.matches(":popover-open")) cursor.hidePopover();
      cursor.showPopover();
    };
    raise();
    const dialogObserver = new MutationObserver(raise);
    dialogObserver.observe(document, { subtree: true, attributes: true, attributeFilter: ["open"] });
    const toggle = (event) => {
      if (event.target === cursor) return;
      if ("newState" in event && event.newState === "open") raise();
    };
    document.addEventListener("toggle", toggle, true);
    document.addEventListener("fullscreenchange", raise);
    const isMac = /Mac/.test(navigator.platform);
    let lastKeyLabel = null, pointerHeld = false, pointerFrame, pendingPointer;
    const cancelPendingPointer = () => {
      if (pointerFrame !== undefined) cancelAnimationFrame(pointerFrame);
      pointerFrame = undefined;
      pendingPointer = undefined;
    };
    const keyPress = (input, held) => {
      if (!options.showKeyPresses) return;
      const label = recordingKeysAreSensitive() ? null : recordingKeyLabel(input, isMac);
      lastKeyLabel = label;
      emit({ type: "key", label, held, width: innerWidth });
    };
    const pointer = (point, phase) => {
      if (!options.showMousePresses || (phase === "move" && !pointerHeld)) return;
      if (phase === "down") pointerHeld = true;
      if (phase === "up") pointerHeld = false;
      const input = { type: "pointer", phase, ...point, width: innerWidth, height: innerHeight };
      if (phase === "move") {
        pendingPointer = input;
        pointerFrame ??= requestAnimationFrame(() => {
          pointerFrame = undefined;
          if (pendingPointer) emit(pendingPointer);
          pendingPointer = undefined;
        });
      } else {
        cancelPendingPointer();
        emit(input);
      }
    };
    const moveHuman = (point) => {
      cursor.style.transform = `translate(${point.x}px, ${point.y}px)`;
      cursor.style.display = "block";
    };
    const pointerMove = (event) => {
      if (event.pointerType === "touch") return;
      const point = { x: event.clientX, y: event.clientY };
      moveHuman(point);
      pointer(point, "move");
    };
    const pointerDown = (event) => {
      if (event.pointerType === "touch") return;
      const point = { x: event.clientX, y: event.clientY };
      moveHuman(point);
      pointer(point, "down");
    };
    const pointerUp = (event) => {
      if (event.pointerType !== "touch") pointer({ x: event.clientX, y: event.clientY }, "up");
    };
    const keyDown = (event) => {
      if (event.isComposing || event.repeat) return;
      keyPress(event, true);
    };
    const keyUp = () => {
      if (!options.showKeyPresses) return;
      emit({ type: "key", label: recordingKeysAreSensitive() ? null : lastKeyLabel, held: false, width: innerWidth });
    };
    const hide = () => {
      cursor.style.display = "none";
      pointerHeld = false;
      cancelPendingPointer();
      if (options.showKeyPresses || options.showMousePresses) emit({ type: "clear" });
    };
    const leave = (event) => { if (event.relatedTarget === null) hide(); };
    const listeners = [["pointermove", pointerMove], ["pointerdown", pointerDown], ["pointerup", pointerUp],
      ["pointercancel", pointerUp], ["keydown", keyDown], ["keyup", keyUp], ["pointerout", leave]];
    for (const [type, listener] of listeners) addEventListener(type, listener, true);
    addEventListener("blur", hide);
    return () => {
      for (const [type, listener] of listeners) removeEventListener(type, listener, true);
      removeEventListener("blur", hide);
      dialogObserver.disconnect();
      document.removeEventListener("toggle", toggle, true);
      document.removeEventListener("fullscreenchange", raise);
      cancelPendingPointer();
      cursor.remove();
      style.remove();
    };
  };
  let recording = null, recordingOptions = "";
  window.__t3Recording = (options) => {
    const key = options ? JSON.stringify(options) : "";
    if (key === recordingOptions && (recording || !options)) return;
    recording?.();
    recording = options && document.documentElement ? installRecording(options) : null;
    recordingOptions = recording ? key : "";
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

/// A failed WKWebView main-frame load (its `NSError` domain and code) by Chromium's code and
/// name; `None` for a load that only stopped (`ERR_ABORTED`), such as a newer navigation or a
/// download.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn webkit_error(domain: &str, code: i64) -> Option<(i32, &'static str)> {
    if domain == "WebKitErrorDomain" {
        return match code {
            // Frame load interrupted by a policy change, and a plug-in taking the load.
            102 | 204 => None,
            101 => Some((-302, "ERR_UNKNOWN_URL_SCHEME")),
            _ => Some((-2, "ERR_FAILED")),
        };
    }
    if domain != "NSURLErrorDomain" && domain != "kCFErrorDomainCFNetwork" {
        return Some((-2, "ERR_FAILED"));
    }
    Some(match code {
        -999 => return None,
        -1000 => (-300, "ERR_INVALID_URL"),
        -1001 => (-118, "ERR_CONNECTION_TIMED_OUT"),
        -1002 => (-302, "ERR_UNKNOWN_URL_SCHEME"),
        -1003 | -1006 => (-105, "ERR_NAME_NOT_RESOLVED"),
        -1004 => (-102, "ERR_CONNECTION_REFUSED"),
        -1005 => (-100, "ERR_CONNECTION_CLOSED"),
        -1007 => (-310, "ERR_TOO_MANY_REDIRECTS"),
        -1009 | -1018 | -1019 | -1020 => (-106, "ERR_INTERNET_DISCONNECTED"),
        -1010 => (-303, "ERR_INVALID_REDIRECT"),
        -1011 | -1017 => (-320, "ERR_INVALID_RESPONSE"),
        -1014 => (-324, "ERR_EMPTY_RESPONSE"),
        -1015 | -1016 => (-330, "ERR_CONTENT_DECODING_FAILED"),
        -1100 => (-6, "ERR_FILE_NOT_FOUND"),
        -1200 => (-107, "ERR_SSL_PROTOCOL_ERROR"),
        -1201 | -1204 => (-201, "ERR_CERT_DATE_INVALID"),
        -1202 | -1203 => (-202, "ERR_CERT_AUTHORITY_INVALID"),
        -1205 => (-117, "ERR_BAD_SSL_CLIENT_AUTH_CERT"),
        -1206 => (-110, "ERR_SSL_CLIENT_AUTH_CERT_NEEDED"),
        _ => (-2, "ERR_FAILED"),
    })
}

/// A WebView2 navigation that completed unsuccessfully (`COREWEBVIEW2_WEB_ERROR_STATUS`) by
/// Chromium's code and name. WebView2 also calls an HTTP error page (a 404) unsuccessful; any
/// response from the server is a page, as Chromium shows it, so `http_status` above 0 is `None`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn webview2_error(status: i32, http_status: i32) -> Option<(i32, &'static str)> {
    if http_status > 0 {
        return None;
    }
    Some(match status {
        1 => (-200, "ERR_CERT_COMMON_NAME_INVALID"),
        2 => (-201, "ERR_CERT_DATE_INVALID"),
        3 => (-117, "ERR_BAD_SSL_CLIENT_AUTH_CERT"),
        4 => (-206, "ERR_CERT_REVOKED"),
        5 => (-207, "ERR_CERT_INVALID"),
        6 => (-109, "ERR_ADDRESS_UNREACHABLE"),
        7 => (-118, "ERR_CONNECTION_TIMED_OUT"),
        8 => (-320, "ERR_INVALID_RESPONSE"),
        9 => (-103, "ERR_CONNECTION_ABORTED"),
        10 => (-101, "ERR_CONNECTION_RESET"),
        11 => (-106, "ERR_INTERNET_DISCONNECTED"),
        12 => (-102, "ERR_CONNECTION_REFUSED"),
        13 => (-105, "ERR_NAME_NOT_RESOLVED"),
        // Cancelled (`window.stop()`, a newer navigation, a download), and an auth prompt the
        // user dismissed, which leaves the server's 401 page.
        14 | 17 | 18 => return None,
        15 => (-310, "ERR_TOO_MANY_REDIRECTS"),
        16 => (-9, "ERR_UNEXPECTED"),
        _ => (-2, "ERR_FAILED"),
    })
}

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
        "recording" => PageEvent::RecordingInput(value.get("input").cloned()?),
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
        PageCommand::Recording(options) => format!(
            "window.__t3Recording && window.__t3Recording({})",
            options.map_or(serde_json::Value::Null, |(keys, mouse)| {
                serde_json::json!({"showKeyPresses": keys, "showMousePresses": mouse})
            })
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{PageCommand, PageEvent, parse_message, script_for, webkit_error, webview2_error};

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
    fn platform_load_failures_take_chromium_names() {
        assert_eq!(webkit_error("NSURLErrorDomain", -1004), Some((-102, "ERR_CONNECTION_REFUSED")));
        assert_eq!(webkit_error("NSURLErrorDomain", -1003), Some((-105, "ERR_NAME_NOT_RESOLVED")));
        assert_eq!(webkit_error("NSURLErrorDomain", -1202), Some((-202, "ERR_CERT_AUTHORITY_INVALID")));
        assert_eq!(webkit_error("NSURLErrorDomain", -999), None);
        assert_eq!(webkit_error("WebKitErrorDomain", 102), None);
        assert_eq!(webkit_error("NSPOSIXErrorDomain", 61), Some((-2, "ERR_FAILED")));
        assert_eq!(webview2_error(12, 0), Some((-102, "ERR_CONNECTION_REFUSED")));
        assert_eq!(webview2_error(13, 0), Some((-105, "ERR_NAME_NOT_RESOLVED")));
        assert_eq!(webview2_error(0, 0), Some((-2, "ERR_FAILED")));
        assert_eq!(webview2_error(0, 404), None);
        assert_eq!(webview2_error(14, 0), None);
        for (_, name) in [webkit_error("NSURLErrorDomain", -1001), webview2_error(7, 0)].into_iter().flatten() {
            assert_eq!(name, "ERR_CONNECTION_TIMED_OUT");
        }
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
