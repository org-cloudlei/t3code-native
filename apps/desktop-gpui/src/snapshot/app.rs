//! SnapShots in the app: the service's hooks into the window, the state Settings reads
//! (`state/desktopSnapShot.ts`), and `SnapShotCoordinator.tsx`, which plays the sound, picks
//! the draft a capture lands in, flies it there and attaches it.

use super::accessibility::Rect;
use super::runtime::{self, Latch};
use super::service::{Destination, Hooks, Settings, SnapShots, WindowInfo};
use super::state::{Event, State};
use super::store::{Pending, Store};
use crate::i18n::{t, t_with};
use crate::model::toast::{Toast, ToastKind};
use crate::state::{Route, Stores};
use crate::ui::composer::ComposerView;
use futures_lite::future::Boxed as BoxFuture;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// `PROVIDER_SEND_TURN_MAX_ATTACHMENTS`.
pub const MAX_ATTACHMENTS: usize = 100;
/// `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES`.
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// `IMAGE_ATTACHMENT_MAX_EDGE`.
const MAX_EDGE: u32 = 2_000;
const DESTINATION_TIMEOUT: Duration = Duration::from_secs(2);

/// CSS `cubic-bezier(x1, y1, x2, y2)` at `t`.
pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    let at = |a: f32, b: f32, s: f32| 3. * (1. - s) * (1. - s) * s * a + 3. * (1. - s) * s * s * b + s * s * s;
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.;
        if at(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at(y1, y2, (lo + hi) / 2.)
}

/// `--ease-drawer`.
pub fn ease_drawer(t: f32) -> f32 {
    bezier(0.32, 0.72, 0., 1., t)
}

pub type Refreshed = Box<dyn FnOnce(Option<State>, &mut App)>;
type Fitted = (Vec<u8>, String, String, Option<(u32, u32)>);

#[derive(Clone, Debug, PartialEq)]
pub struct PendingAnimation {
    pub id: String,
    /// The composer route key the capture lands in.
    pub key: String,
    pub source: Option<Value>,
}

enum Request {
    Emit(Event),
    Window(Latch<Option<WindowInfo>>),
    Activate,
    BeginTransition {
        id: String,
        source: Rect,
        png: Arc<Vec<u8>>,
        flash: bool,
        destination: Option<Rect>,
        reply: Latch<bool>,
    },
    Flash {
        bounds: Rect,
        animated: bool,
        reply: Latch<()>,
    },
    DisposeFeedback,
    Animate {
        id: String,
        destination: Destination,
        reply: Latch<()>,
    },
    Dismiss(String),
    Complete {
        id: String,
        reply: Latch<()>,
    },
}

struct AppHooks {
    requests: async_channel::Sender<Request>,
    animating: Arc<AtomicBool>,
}

impl AppHooks {
    fn ask<T: Clone + Send + 'static>(&self, make: impl FnOnce(Latch<T>) -> Request, fallback: T) -> BoxFuture<T> {
        let reply = Latch::default();
        let sent = self.requests.try_send(make(reply.clone())).is_ok();
        Box::pin(async move {
            if !sent {
                return fallback;
            }
            reply.wait().await
        })
    }
}

impl Hooks for AppHooks {
    fn emit(&self, event: Event) {
        let _ = self.requests.try_send(Request::Emit(event));
    }
    fn window(&self) -> BoxFuture<Option<WindowInfo>> {
        self.ask(Request::Window, None)
    }
    fn reveal(&self) -> BoxFuture<()> {
        Box::pin(async {})
    }
    fn activate(&self) {
        let _ = self.requests.try_send(Request::Activate);
    }
    fn begin_transition(&self, id: String, source: Rect, png: Arc<Vec<u8>>, flash: bool, destination: Option<Rect>) -> BoxFuture<bool> {
        self.ask(
            |reply| Request::BeginTransition {
                id,
                source,
                png,
                flash,
                destination,
                reply,
            },
            false,
        )
    }
    fn flash(&self, bounds: Rect, animated: bool) -> BoxFuture<()> {
        self.ask(|reply| Request::Flash { bounds, animated, reply }, ())
    }
    fn dispose_feedback(&self) {
        let _ = self.requests.try_send(Request::DisposeFeedback);
    }
    fn transition_animating(&self) -> bool {
        self.animating.load(Ordering::Acquire)
    }
    fn animate_transition(&self, id: String, destination: Destination) -> BoxFuture<()> {
        self.ask(|reply| Request::Animate { id, destination, reply }, ())
    }
    fn dismiss_transition(&self, id: &str) {
        let _ = self.requests.try_send(Request::Dismiss(id.to_owned()));
    }
    fn complete_transition(&self, id: String) -> BoxFuture<()> {
        self.ask(|reply| Request::Complete { id, reply }, ())
    }
}

pub struct SnapShotStore {
    pub service: Arc<SnapShots>,
    pub state: Option<State>,
    /// Why the last background read failed: its title and message.
    pub refresh_error: Option<(String, String)>,
    refresh_id: u64,
    settings: Settings,
    animations: Vec<PendingAnimation>,
    reported: HashSet<String>,
    landings: HashMap<String, Latch<()>>,
    window: Option<AnyWindowHandle>,
    composer: Option<WeakEntity<ComposerView>>,
    last_target: Option<Route>,
    targets: HashMap<String, Option<String>>,
    sounded: HashSet<String>,
    failures: HashMap<String, HashSet<&'static str>>,
    draining: bool,
    rerun: bool,
    overlay: super::overlay::Overlay,
}

struct Global(Entity<SnapShotStore>);

impl gpui_kit::Global for Global {}

pub fn store(cx: &App) -> Option<Entity<SnapShotStore>> {
    cx.try_global::<Global>().map(|g| g.0.clone())
}

fn platform() -> Arc<dyn super::service::Platform> {
    #[cfg(target_os = "linux")]
    return Arc::new(super::linux_platform::LinuxPlatform::new(super::linux_platform::Linux::system()));
    #[cfg(target_os = "macos")]
    return Arc::new(super::mac::MacPlatform::new());
    #[cfg(target_os = "windows")]
    return Arc::new(super::windows::WindowsPlatform::new());
}

/// Starts SnapShots for the app: the service, its shortcut for the saved settings, and the
/// coordinator.
pub fn init(cx: &mut App) {
    let (requests, inbox) = async_channel::unbounded();
    let animating = Arc::new(AtomicBool::new(false));
    let hooks = Arc::new(AppHooks {
        requests,
        animating: animating.clone(),
    });
    let service = SnapShots::new(platform(), hooks, Store::new(super::store::default_directory()));
    let stores = Stores::get(cx);
    let settings = Settings::from_client(&stores.prefs.read(cx).prefs.client);
    let entity = cx.new(|_| SnapShotStore {
        service: service.clone(),
        state: None,
        refresh_error: None,
        refresh_id: 0,
        settings: settings.clone(),
        animations: Vec::new(),
        reported: HashSet::new(),
        landings: HashMap::new(),
        window: None,
        composer: None,
        last_target: None,
        targets: HashMap::new(),
        sounded: HashSet::new(),
        failures: HashMap::new(),
        draining: false,
        rerun: false,
        overlay: super::overlay::Overlay::new(animating),
    });
    cx.set_global(Global(entity.clone()));
    {
        let service = service.clone();
        runtime::detach(async move { service.initialize(settings).await });
    }
    let weak = entity.downgrade();
    cx.spawn(async move |cx| {
        while let Ok(request) = inbox.recv().await {
            if weak.update(cx, |store, cx| store.handle(request, cx)).is_err() {
                return;
            }
        }
    })
    .detach();
    let weak = entity.downgrade();
    cx.observe(&stores.prefs, move |prefs, cx| {
        let settings = Settings::from_client(&prefs.read(cx).prefs.client);
        let _ = weak.update(cx, |store, cx| store.settings_changed(settings, cx));
    })
    .detach();
    let weak = entity.downgrade();
    cx.observe(&stores.nav, move |nav, cx| {
        let view = nav.read(cx).view().clone();
        if matches!(view, Route::Thread(_) | Route::Draft { .. }) {
            let _ = weak.update(cx, |store, _| store.last_target = Some(view));
        }
    })
    .detach();
    cx.on_app_quit(move |cx| {
        if let Some(store) = store(cx) {
            store.read(cx).service.close();
        }
        async {}
    })
    .detach();
}

/// The window and composer captures land in, and drains when it gains focus.
pub fn attach_window<T: 'static>(window: &mut Window, composer: WeakEntity<ComposerView>, cx: &mut Context<T>) {
    let Some(store) = store(cx) else { return };
    let handle = window.window_handle();
    store.update(cx, |store, cx| {
        store.window = Some(handle);
        store.composer = Some(composer);
        store.drain(cx);
    });
    cx.observe_window_activation(window, move |_, window, cx| {
        let active = window.is_window_active();
        if let Some(store) = self::store(cx) {
            store.update(cx, |store, cx| {
                if active {
                    store.drain(cx);
                    if matches!(Stores::get(cx).nav.read(cx).route, Route::Settings) {
                        store.refresh(None, cx);
                    }
                } else {
                    store.dismiss_all(cx);
                }
            });
        }
    })
    .detach();
}

/// The captures still flying into the draft at `key`.
pub fn pending_for(key: &str, cx: &App) -> Vec<PendingAnimation> {
    store(cx).map_or_else(Vec::new, |store| {
        store.read(cx).animations.iter().filter(|a| a.key == key).cloned().collect()
    })
}

pub fn animations_enabled(cx: &App) -> bool {
    !cx.reduce_motion()
        && store(cx).is_some_and(|store| {
            let settings = &store.read(cx).settings;
            settings.enabled && settings.animations
        })
}

/// `setSnapShotAnimationDestination`: the tile's frame, once per capture.
pub fn report_destination(id: &str, bounds: Bounds<Pixels>, source: Option<Value>, window: &mut Window, cx: &mut App) {
    let Some(store) = store(cx) else { return };
    if cx.reduce_motion() || bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return;
    }
    if store.read(cx).reported.contains(id) {
        return;
    }
    let theme = cx.theme();
    let window_bounds = window.bounds();
    let viewport = window.viewport_size();
    let f = |p: Pixels| f64::from(f32::from(p));
    let frame = Rect::new(
        f(window_bounds.origin.x + bounds.origin.x),
        f(window_bounds.origin.y + bounds.origin.y),
        f(bounds.size.width),
        f(bounds.size.height),
    );
    let relative = (viewport.width > px(0.) && viewport.height > px(0.)).then(|| {
        Rect::new(
            f(bounds.origin.x) / f(viewport.width),
            f(bounds.origin.y) / f(viewport.height),
            f(bounds.size.width) / f(viewport.width),
            f(bounds.size.height) / f(viewport.height),
        )
    });
    let details = source.as_ref().map(|source| {
        let text = |key: &str| source.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        (
            text("appName"),
            text("windowTitle"),
            source.get("appIconDataUrl").and_then(Value::as_str).map(str::to_owned),
        )
    });
    let destination = Destination {
        frame,
        relative_frame: relative,
        background: theme.background,
        border: theme.border.opacity(0.8),
        border_width: 1.,
        corner_radius: 8.,
        scale_factor: window.scale_factor(),
        details,
    };
    let id = id.to_owned();
    store.update(cx, |store, _| {
        store.reported.insert(id.clone());
        let landed = store.landings.entry(id.clone()).or_default().clone();
        let service = store.service.clone();
        runtime::detach(async move {
            service.set_animation_destination(&id, destination).await;
            landed.set(());
        });
    });
}

impl SnapShotStore {
    fn handle(&mut self, request: Request, cx: &mut Context<Self>) {
        match request {
            Request::Emit(event) => self.on_event(event, cx),
            Request::Window(reply) => {
                let info = self.window.and_then(|handle| {
                    handle
                        .update(cx, |_, window, _| {
                            let bounds = window.bounds();
                            let f = |p: Pixels| f64::from(f32::from(p));
                            let title = window.window_title();
                            WindowInfo {
                                title: if title.is_empty() { "T3 Code".into() } else { title },
                                bounds: Rect::new(
                                    f(bounds.origin.x),
                                    f(bounds.origin.y),
                                    f(bounds.size.width),
                                    f(bounds.size.height),
                                ),
                            }
                        })
                        .ok()
                });
                reply.set(info);
            }
            Request::Activate => {
                if let Some(handle) = self.window {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                }
            }
            Request::BeginTransition {
                id,
                source,
                png,
                flash,
                destination,
                reply,
            } => self.overlay.begin(id, source, png, flash, destination, reply, cx),
            Request::Flash { bounds, animated, reply } => self.overlay.flash(bounds, animated, reply, cx),
            Request::DisposeFeedback => self.overlay.dispose(cx),
            Request::Animate { id, destination, reply } => self.overlay.animate(&id, destination, reply, cx),
            Request::Dismiss(id) => self.overlay.dismiss(&id, cx),
            Request::Complete { id, reply } => self.overlay.complete(&id, reply, cx),
        }
    }

    fn settings_changed(&mut self, settings: Settings, cx: &mut Context<Self>) {
        if settings == self.settings {
            return;
        }
        let enabled = settings.enabled && !self.settings.enabled;
        self.settings = settings.clone();
        let service = self.service.clone();
        runtime::detach(async move { service.configure(settings).await });
        if enabled {
            self.drain(cx);
        }
        cx.notify();
    }

    /// Reads the capture state now (`refreshDesktopSnapShotState`); only the newest read lands.
    pub fn refresh(&mut self, done: Option<Refreshed>, cx: &mut Context<Self>) {
        self.refresh_id += 1;
        let request = self.refresh_id;
        let service = self.service.clone();
        let read = runtime::spawn(async move { service.state().await });
        cx.spawn(async move |this, cx| {
            let state = read.await;
            let current = this
                .update(cx, |store, cx| {
                    let current = store.refresh_id == request;
                    if current {
                        store.state = Some(state.clone());
                        store.refresh_error = None;
                        cx.notify();
                    }
                    current
                })
                .unwrap_or(false);
            if let Some(done) = done {
                cx.update(|cx| done(current.then_some(state), cx));
            }
        })
        .detach();
    }

    pub(super) fn overlay_mut(&mut self) -> &mut super::overlay::Overlay {
        &mut self.overlay
    }

    fn enabled(&self) -> bool {
        self.settings.enabled
    }

    fn play_sound(&mut self, id: &str) {
        if !self.settings.play_sound || !self.sounded.insert(id.to_owned()) {
            return;
        }
        super::sound::play(self.settings.sound);
    }

    fn report_once(&mut self, id: &str, failure: &'static str, title: String, description: String, cx: &mut Context<Self>) {
        if !self.enabled() || !self.failures.entry(id.to_owned()).or_default().insert(failure) {
            return;
        }
        Stores::get(cx).show_toast(Toast::new(Some(ToastKind::Error), title).description(description), cx);
    }

    fn route_key(route: &Route) -> Option<String> {
        match route {
            Route::Thread(id) => Some(format!("thread:{id}")),
            Route::Draft { project_id } => Some(format!("draft:{}", project_id.as_deref().unwrap_or(""))),
            _ => None,
        }
    }

    /// `resolveExistingSnapShotTarget`: the last thread or draft on screen, while it exists.
    fn existing_target(&self, cx: &App) -> Option<String> {
        let route = self.last_target.as_ref()?;
        if let Route::Thread(id) = route
            && Stores::get(cx).shell.read(cx).shell.thread(id).is_none()
        {
            return None;
        }
        Self::route_key(route)
    }

    /// `resolveTarget`: the last thread or draft, else a new draft in the default project.
    fn resolve_target(&mut self, id: &str, cx: &mut Context<Self>) -> Option<String> {
        if let Some(Some(key)) = self.targets.get(id) {
            return Some(key.clone());
        }
        if let Some(key) = self.existing_target(cx) {
            self.targets.insert(id.to_owned(), Some(key.clone()));
            return Some(key);
        }
        let stores = Stores::get(cx);
        let project = stores.shell.read(cx).shell.default_project().map(|p| p.id.clone())?;
        let route = Route::Draft {
            project_id: Some(project),
        };
        stores.navigate(route.clone(), cx);
        self.last_target = Some(route.clone());
        let key = Self::route_key(&route)?;
        self.targets.insert(id.to_owned(), Some(key.clone()));
        Some(key)
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        if matches!(event, Event::ShortcutChanged) {
            if matches!(Stores::get(cx).nav.read(cx).route, Route::Settings) {
                self.refresh(None, cx);
            }
            return;
        }
        if !self.enabled() {
            return;
        }
        match event {
            Event::Requested(id) => {
                // Creating a draft would navigate before a self-capture finishes.
                if let Some(key) = self.existing_target(cx) {
                    self.targets.insert(id, Some(key));
                }
            }
            Event::Started(id) => {
                self.play_sound(&id);
                let key = self.resolve_target(&id, cx);
                if let Some(key) = key
                    && self.settings.animations
                    && !cx.reduce_motion()
                    && !self.animations.iter().any(|a| a.id == id)
                {
                    self.animations.insert(0, PendingAnimation { id, key, source: None });
                    cx.notify();
                }
            }
            Event::Ready(_) => self.drain(cx),
            Event::Failed(id) => {
                if let Some(id) = &id {
                    self.targets.remove(id);
                }
                self.dismiss_failed(id.as_deref(), cx);
                let service = self.service.clone();
                let read = runtime::spawn(async move { service.state().await });
                cx.spawn(async move |this, cx| {
                    let state = read.await;
                    let _ = this.update(cx, |store, cx| {
                        if !store.enabled() {
                            return;
                        }
                        let description = state.message.clone().unwrap_or_else(|| t("Try the capture again."));
                        Stores::get(cx).show_toast(
                            Toast::new(Some(ToastKind::Error), t("Snapshot failed")).description(description),
                            cx,
                        );
                        store.state = Some(state);
                        cx.notify();
                    });
                })
                .detach();
            }
            Event::ShortcutChanged => {}
        }
    }

    fn dismiss(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.animations.iter().any(|a| a.id == id) {
            self.finish(id, cx);
            self.service.dismiss_animation(id);
        }
    }

    fn dismiss_failed(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        match id {
            Some(id) => {
                self.sounded.remove(id);
                self.dismiss(id, cx);
            }
            None => {
                self.sounded.clear();
                self.dismiss_all(cx);
            }
        }
    }

    fn dismiss_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.animations.drain(..).map(|a| a.id).collect();
        self.reported.clear();
        self.landings.clear();
        for id in ids {
            self.service.dismiss_animation(&id);
        }
        cx.notify();
    }

    fn finish(&mut self, id: &str, cx: &mut Context<Self>) {
        self.animations.retain(|a| a.id != id);
        self.reported.remove(id);
        self.landings.remove(id);
        cx.notify();
    }

    /// `drain`: delivers every pending capture, oldest first.
    pub fn drain(&mut self, cx: &mut Context<Self>) {
        if !self.enabled() {
            return;
        }
        if self.draining {
            self.rerun = true;
            return;
        }
        self.draining = true;
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let _ = this.update(cx, |store, _| store.rerun = false);
                let pending = service.list_pending().await;
                let pending = match pending {
                    Ok(pending) => pending,
                    Err(operation) => {
                        let _ = this.update(cx, |store, cx| {
                            store.dismiss_all(cx);
                            if store.enabled() {
                                Stores::get(cx).show_toast(
                                    Toast::new(Some(ToastKind::Error), t("Snapshot failed"))
                                        .description(operation.message()),
                                    cx,
                                );
                            }
                        });
                        break;
                    }
                };
                for item in pending {
                    let Ok(Some(key)) = this.update(cx, |store, cx| {
                        if !store.enabled() {
                            return None;
                        }
                        store.play_sound(&item.id);
                        let key = store.resolve_target(&item.id, cx);
                        if key.is_none() {
                            store.dismiss(&item.id, cx);
                            store.report_once(
                                &item.id,
                                "missing-project",
                                t("Snapshot taken, but no project is available"),
                                t("Add a project, then capture the window again."),
                                cx,
                            );
                        }
                        key
                    }) else {
                        continue;
                    };
                    let id = item.id.clone();
                    match deliver(&this, &service, item, key, cx).await {
                        Ok(()) => {
                            let _ = this.update(cx, |store, _| {
                                store.targets.remove(&id);
                                store.sounded.remove(&id);
                                store.failures.remove(&id);
                            });
                        }
                        Err(error) => {
                            let _ = this.update(cx, |store, cx| {
                                store.dismiss(&id, cx);
                                let description = t_with("Capture {id}: {error}", &[("id", &id), ("error", &error)]);
                                store.report_once(&id, "delivery", t("Snapshot failed"), description, cx);
                            });
                        }
                    }
                }
                let again = this.update(cx, |store, _| store.rerun && store.enabled()).unwrap_or(false);
                if !again {
                    break;
                }
            }
            let _ = this.update(cx, |store, _| store.draining = false);
        })
        .detach();
    }
}

/// The captured image as the composer sends it (`compressImageToByteLimit`): fitted to the
/// attachment edge, then re-encoded as JPEG only when it is still over the byte limit.
pub fn fit_for_attachment(png: Vec<u8>, name: &str) -> Result<Fitted, String> {
    let too_large = || t("The captured window is too large to attach.");
    let (width, height) = super::image::png_size(&png).ok_or_else(too_large)?;
    let fitted = if width.max(height) > MAX_EDGE {
        let scale = MAX_EDGE as f64 / width.max(height) as f64;
        let size = (
            ((width as f64 * scale).round() as u32).max(1),
            ((height as f64 * scale).round() as u32).max(1),
        );
        Some((super::image::fit_png(png.clone(), size).map_err(|_| too_large())?, size))
    } else {
        None
    };
    match fitted {
        Some((bytes, size)) if bytes.len() <= MAX_IMAGE_BYTES => {
            return Ok((bytes, "image/png".into(), name.into(), Some(size)));
        }
        None if png.len() <= MAX_IMAGE_BYTES => return Ok((png, "image/png".into(), name.into(), None)),
        _ => {}
    }
    let source = fitted.map(|(bytes, _)| bytes).unwrap_or(png);
    let image = ::image::load_from_memory(&source).map_err(|_| too_large())?;
    for quality in [92u8, 85, 75, 65, 55, 45] {
        let mut out = Vec::new();
        let encoder = ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        if image.to_rgb8().write_with_encoder(encoder).is_ok() && out.len() <= MAX_IMAGE_BYTES {
            let jpeg = format!("{}.jpg", name.rsplit_once('.').map_or(name, |(stem, _)| stem));
            return Ok((out, "image/jpeg".into(), jpeg, Some((image.width(), image.height()))));
        }
    }
    Err(too_large())
}

/// `resizeSnapShotSource`: an element tree's bounds follow the attached image's size.
pub fn resize_source(mut source: Value, size: Option<(u32, u32)>) -> Value {
    let Some((width, height)) = size else { return source };
    let Some(accessibility) = source.get_mut("accessibility") else {
        return source;
    };
    if accessibility.get("format").and_then(Value::as_str) != Some("element-tree") {
        return source;
    }
    let old = |key: &str| accessibility.pointer(&format!("/imageSize/{key}")).and_then(Value::as_f64).unwrap_or(0.);
    let (old_width, old_height) = (old("width"), old("height"));
    if old_width <= 0. || old_height <= 0. || (old_width as u32 == width && old_height as u32 == height) {
        return source;
    }
    let (sx, sy) = (width as f64 / old_width, height as f64 / old_height);
    fn resize(node: &mut Value, sx: f64, sy: f64, width: f64, height: f64) {
        if let Some(bounds) = node.get("bounds").filter(|b| !b.is_null()).cloned() {
            let v = |k: &str| bounds.get(k).and_then(Value::as_f64).unwrap_or(0.);
            let round = |n: f64| (n + 0.5).floor();
            let x = round(v("x") * sx).min(width);
            let y = round(v("y") * sy).min(height);
            let right = round((v("x") + v("width")) * sx).min(width);
            let bottom = round((v("y") + v("height")) * sy).min(height);
            node["bounds"] = if right > x && bottom > y {
                serde_json::json!({"x": x as u64, "y": y as u64, "width": (right - x) as u64, "height": (bottom - y) as u64})
            } else {
                Value::Null
            };
        }
        if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                resize(child, sx, sy, width, height);
            }
        }
    }
    if let Some(root) = accessibility.get_mut("root") {
        resize(root, sx, sy, width as f64, height as f64);
    }
    accessibility["imageSize"] = serde_json::json!({"width": width, "height": height});
    source
}

/// A PNG data URL decoded once into what GPUI paints.
pub fn decode_icon(url: &str) -> Option<Arc<RenderImage>> {
    use base64::Engine;
    let data = url.strip_prefix("data:image/png;base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    let mut pixels = ::image::load_from_memory(&bytes).ok()?.into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([::image::Frame::new(pixels)])))
}

/// `deliverSnapShot`.
async fn deliver(
    this: &WeakEntity<SnapShotStore>,
    service: &Arc<SnapShots>,
    item: Pending,
    key: String,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let id = item.id.clone();
    let mut source = serde_json::to_value(&item.source).map_err(|e| e.to_string())?;
    let _ = this.update(cx, |store, cx| {
        if let Some(animation) = store.animations.iter_mut().find(|a| a.id == id) {
            animation.source = Some(source.clone());
            cx.notify();
        }
    });
    let (capture, png) = service.read(&id).await.map_err(|o| o.message().to_owned())?;
    let name = capture.name.clone();
    let prepared = runtime::unblock(move || {
        fit_for_attachment(png, &name).map(|(bytes, mime, name, size)| {
            let icon = item.source.app_icon_data_url.as_deref().and_then(decode_icon);
            (bytes, mime, name, size, icon)
        })
    })
    .await;
    let (bytes, mime, name, size, icon) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = this.update(cx, |store, cx| store.finish(&id, cx));
            return Err(error);
        }
    };
    source = resize_source(source, size);
    let (window, composer) = this
        .update(cx, |store, _| (store.window, store.composer.clone()))
        .map_err(|_| t("Try the capture again."))?;
    let (Some(window), Some(composer)) = (window, composer) else {
        return Err(t("Try the capture again."));
    };
    let attached = window
        .update(cx, |_, window, cx| {
            composer.update(cx, |composer, cx| {
                composer.attach_snapshot(&key, id.clone(), name, mime, bytes, source, icon, window, cx)
            })
        })
        .map_err(|_| t("Try the capture again."))?
        .map_err(|_| t("Try the capture again."))?;
    attached?;
    let landing = this
        .update(cx, |store, _| {
            store
                .animations
                .iter()
                .any(|a| a.id == id)
                .then(|| store.landings.entry(id.clone()).or_default().clone())
        })
        .ok()
        .flatten();
    if let Some(landing) = landing {
        // Paint the attachment before the overlay goes, so landing shows no gap.
        runtime::timeout(DESTINATION_TIMEOUT, landing.wait()).await;
        let _ = this.update(cx, |store, cx| store.finish(&id, cx));
    }
    service.acknowledge(&id).await.map_err(|o| o.message().to_owned())?;
    let _ = window.update(cx, |_, window, cx| {
        let _ = composer.update(cx, |composer, cx| composer.focus(window, cx));
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ease_drawer, fit_for_attachment, resize_source};

    #[test]
    fn ease_drawer_follows_the_css_curve() {
        assert!(ease_drawer(0.).abs() < 1e-4);
        assert!((ease_drawer(1.) - 1.).abs() < 1e-4);
        assert!(ease_drawer(0.5) > 0.85);
    }

    #[test]
    fn resizes_element_tree_bounds_with_the_image() {
        let source = serde_json::json!({
            "appName": "Editor",
            "accessibility": {
                "format": "element-tree",
                "coordinateSpace": "captured-image",
                "imageSize": {"width": 2560, "height": 1600},
                "truncated": false,
                "root": {"role": "window", "bounds": {"x": 0, "y": 0, "width": 2560, "height": 1600}, "children": [
                    {"role": "button", "bounds": {"x": 1280, "y": 800, "width": 1, "height": 1}, "children": []}
                ]}
            }
        });
        let resized = resize_source(source.clone(), Some((2000, 1250)));
        assert_eq!(resized["accessibility"]["imageSize"], serde_json::json!({"width": 2000, "height": 1250}));
        assert_eq!(
            resized["accessibility"]["root"]["bounds"],
            serde_json::json!({"x": 0, "y": 0, "width": 2000, "height": 1250})
        );
        assert_eq!(
            resized["accessibility"]["root"]["children"][0]["bounds"],
            serde_json::json!({"x": 1000, "y": 625, "width": 1, "height": 1})
        );
        assert_eq!(resize_source(source.clone(), None), source);
    }

    #[test]
    fn fits_large_captures_to_the_attachment_edge() {
        let image = ::image::RgbaImage::from_pixel(2560, 1600, ::image::Rgba([1, 2, 3, 255]));
        let png = super::super::image::encode(&::image::DynamicImage::ImageRgba8(image)).unwrap();
        let (bytes, mime, name, size) = fit_for_attachment(png, "window.png").unwrap();
        assert_eq!((mime.as_str(), name.as_str(), size), ("image/png", "window.png", Some((2000, 1250))));
        assert_eq!(super::super::image::png_size(&bytes), Some((2000, 1250)));
        let small = super::super::test_png();
        assert_eq!(fit_for_attachment(small.clone(), "w.png").unwrap().0, small);
    }
}
