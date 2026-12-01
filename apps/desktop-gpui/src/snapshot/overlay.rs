//! The capture feedback macOS and Windows draw themselves (`SnapShotTransition.ts`,
//! `SnapShotFlash` in `DesktopSnapShot.ts`): a click-through window over the captured window
//! that flashes, then flies the screenshot into its composer tile. Linux compositors draw
//! their own, so this never opens there. Frames are requested only while something moves.

use super::accessibility::Rect;
use super::app::{SnapShotStore, bezier};
use super::runtime::Latch;
use super::service::Destination;
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MIN_DURATION_MS: f64 = 280.;
const MAX_DURATION_MS: f64 = 680.;
const DURATION_DISTANCE_SCALE: f64 = 2_000.;
const TIMEOUT: Duration = Duration::from_secs(6);
const FLASH_PEAK: f32 = 0.08;

/// `snapShotAnimationDurationMs`: longer flights for farther destinations.
pub fn duration_ms(source: Rect, target: Rect) -> f64 {
    let distance = ((source.x + source.width / 2. - target.x - target.width / 2.).powi(2)
        + (source.y + source.height / 2. - target.y - target.height / 2.).powi(2))
    .sqrt();
    MAX_DURATION_MS - (MAX_DURATION_MS - MIN_DURATION_MS) * (-distance / DURATION_DISTANCE_SCALE).exp()
}

/// `cubic-bezier(.2,.8,.2,1)`.
fn flight_easing(t: f32) -> f32 {
    bezier(0.2, 0.8, 0.2, 1., t)
}

/// The flash's keyframes: hold, then fade (`startCaptureFlash`).
fn flash_opacity(t: f32) -> f32 {
    let t = flight_easing(t.clamp(0., 1.));
    if t < 0.38 {
        FLASH_PEAK
    } else if t < 0.68 {
        FLASH_PEAK + (0.02 - FLASH_PEAK) * (t - 0.38) / 0.3
    } else {
        0.02 * (1. - (t - 0.68) / 0.32)
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Rect::new(left, top, right - left, bottom - top)
}

fn bounds_of(rect: Rect) -> Bounds<Pixels> {
    Bounds::new(
        point(px(rect.x as f32), px(rect.y as f32)),
        size(px(rect.width.max(1.) as f32), px(rect.height.max(1.) as f32)),
    )
}

struct Flight {
    start: Instant,
    duration: Duration,
    target: Rect,
    destination: Destination,
    landed: Latch<()>,
}

/// One capture's card.
pub struct Card {
    origin: Rect,
    source: Rect,
    image: Arc<RenderImage>,
    flash_start: Option<Instant>,
    flight: Option<Flight>,
    details: Option<(String, String)>,
}

impl Card {
    fn moving(&self) -> bool {
        self.flash_start.is_some_and(|at| at.elapsed() < Duration::from_millis(300))
            || self.flight.as_ref().is_some_and(|f| f.start.elapsed() < f.duration)
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let local = |rect: Rect| (rect.x - self.origin.x, rect.y - self.origin.y, rect.width, rect.height);
        let (mut x, mut y, mut w, mut h) = local(self.source);
        let mut radius = 12.;
        let mut border = (0., transparent_black());
        let mut background = gpui_kit::white();
        let mut details_opacity = 0.;
        if let Some(flight) = &self.flight {
            let progress = (flight.start.elapsed().as_secs_f32() / flight.duration.as_secs_f32()).min(1.);
            let eased = flight_easing(progress) as f64;
            let (tx, ty, tw, th) = local(flight.target);
            x += (tx - x) * eased;
            y += (ty - y) * eased;
            w += (tw - w) * eased;
            h += (th - h) * eased;
            radius = 12. + (flight.destination.corner_radius - 12.) * eased as f32;
            border = (flight.destination.border_width, flight.destination.border.opacity(eased as f32));
            background = flight.destination.background;
            let fade_from = 1. - 125. / flight.duration.as_millis().max(1) as f32;
            details_opacity = ((progress - fade_from) / (1. - fade_from)).clamp(0., 1.);
            if progress >= 1. && flight.landed.get().is_none() {
                // One more frame paints the landed card before the composer reveals its tile.
                let landed = flight.landed.clone();
                window.on_next_frame(move |_, _| landed.set(()));
            }
        }
        let flash = self
            .flash_start
            .map(|at| flash_opacity(at.elapsed().as_secs_f32() / 0.3))
            .unwrap_or(0.);
        if self.moving() {
            window.request_animation_frame();
        }
        let scale = self.flight.as_ref().map_or(1., |f| f.destination.scale_factor);
        div().size_full().child(
            div()
                .absolute()
                .left(px(x as f32))
                .top(px(y as f32))
                .w(px(w as f32))
                .h(px(h as f32))
                .overflow_hidden()
                .rounded(px(radius))
                .bg(background)
                .border(px(border.0))
                .border_color(border.1)
                .child(img(self.image.clone()).size_full().object_fit(ObjectFit::Cover))
                .when_some(self.details.clone().filter(|_| details_opacity > 0.), |card, (app, title)| {
                    card.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .px(px(10. * scale))
                            .pt(px(24. * scale))
                            .pb(px(8. * scale))
                            .opacity(details_opacity)
                            .bg(linear_gradient(
                                0.,
                                linear_color_stop(black().opacity(0.85), 0.),
                                linear_color_stop(black().opacity(0.), 1.),
                            ))
                            .text_size(px(11. * scale))
                            .text_color(gpui_kit::white())
                            .child(div().truncate().child(app))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(9. * scale))
                                    .text_color(gpui_kit::white().opacity(0.7))
                                    .child(title),
                            ),
                    )
                })
                .when(flash > 0., |card| {
                    card.child(div().absolute().inset_0().bg(gpui_kit::white().opacity(flash)))
                }),
        )
    }
}

use gpui_kit::prelude::FluentBuilder;

/// The white `SnapShotFlash` window.
pub struct FlashView {
    start: Instant,
    duration: Duration,
    animated: bool,
}

impl Render for FlashView {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let progress = (self.start.elapsed().as_secs_f32() / self.duration.as_secs_f32()).min(1.);
        let opacity = if self.animated { FLASH_PEAK * (1. - progress) } else { FLASH_PEAK };
        if progress < 1. && self.animated {
            window.request_animation_frame();
        }
        div().size_full().bg(gpui_kit::white().opacity(opacity))
    }
}

struct Active {
    id: String,
    window: WindowHandle<Card>,
    card: Entity<Card>,
}

/// The transition and flash windows of the capture in flight.
pub struct Overlay {
    animating: Arc<AtomicBool>,
    active: Option<Active>,
    flash: Option<AnyWindowHandle>,
}

fn options(bounds: Rect) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds_of(bounds))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..WindowOptions::default()
    }
}

fn decode(png: &[u8]) -> Option<Arc<RenderImage>> {
    let mut pixels = ::image::load_from_memory(png).ok()?.into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([::image::Frame::new(pixels)])))
}

impl Overlay {
    pub fn new(animating: Arc<AtomicBool>) -> Self {
        Overlay {
            animating,
            active: None,
            flash: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        id: String,
        source: Rect,
        png: Arc<Vec<u8>>,
        flash: bool,
        destination: Option<Rect>,
        reply: Latch<bool>,
        cx: &mut Context<SnapShotStore>,
    ) {
        self.dispose(cx);
        let Some(image) = decode(&png) else {
            reply.set(false);
            return;
        };
        let origin = union(source, destination.unwrap_or(source));
        let card = Card {
            origin,
            source,
            image,
            flash_start: flash.then(Instant::now),
            flight: None,
            details: None,
        };
        let opened = cx.open_window(options(origin), |window, cx| {
            super::platform_overlay(window);
            cx.new(|_| card)
        });
        let Ok(window) = opened else {
            reply.set(false);
            return;
        };
        let Ok(card) = window.entity(cx) else {
            reply.set(false);
            return;
        };
        self.active = Some(Active { id: id.clone(), window, card });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TIMEOUT).await;
            let _ = this.update(cx, |store, cx| store.overlay_timeout(&id, cx));
        })
        .detach();
        reply.set(true);
    }

    pub fn timeout(&mut self, id: &str, cx: &mut App) {
        if self.active.as_ref().is_some_and(|a| a.id == id) {
            self.dispose(cx);
        }
    }

    pub fn flash(&mut self, bounds: Rect, animated: bool, reply: Latch<()>, cx: &mut Context<SnapShotStore>) {
        if let Some(window) = self.flash.take() {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        let duration = Duration::from_millis(if animated { 180 } else { 60 });
        let opened = cx.open_window(options(bounds), |window, cx| {
            super::platform_overlay(window);
            cx.new(|_| FlashView {
                start: Instant::now(),
                duration,
                animated,
            })
        });
        if let Ok(window) = opened {
            let handle: AnyWindowHandle = window.into();
            self.flash = Some(handle);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(duration).await;
                let _ = this.update(cx, |store, cx| store.close_flash(handle, cx));
            })
            .detach();
        }
        reply.set(());
    }

    pub fn close_flash(&mut self, handle: AnyWindowHandle, cx: &mut App) {
        if self.flash == Some(handle) {
            self.flash = None;
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    pub fn animate(&mut self, id: &str, destination: Destination, reply: Latch<()>, cx: &mut Context<SnapShotStore>) {
        let Some(active) = self.active.as_ref().filter(|a| a.id == id) else {
            reply.set(());
            return;
        };
        let landed = Latch::default();
        let animating = self.animating.clone();
        active.card.update(cx, |card, cx| {
            if card.flight.is_some() {
                if let Some((app, title, _)) = destination.details.clone() {
                    card.details = Some((app, title));
                }
                return;
            }
            let duration = Duration::from_millis(duration_ms(card.source, destination.frame) as u64);
            card.details = destination.details.clone().map(|(app, title, _)| (app, title));
            card.flight = Some(Flight {
                start: Instant::now(),
                duration,
                target: destination.frame,
                destination,
                landed: landed.clone(),
            });
            animating.store(true, Ordering::Release);
            cx.notify();
        });
        let _ = active.window.update(cx, |_, window, _| window.refresh());
        let animating = self.animating.clone();
        cx.background_executor()
            .spawn(async move {
                landed.wait().await;
                animating.store(false, Ordering::Release);
                reply.set(());
            })
            .detach();
    }

    pub fn dismiss(&mut self, id: &str, cx: &mut App) {
        if self.active.as_ref().is_some_and(|a| a.id == id) {
            self.dispose(cx);
        }
    }

    pub fn complete(&mut self, id: &str, reply: Latch<()>, cx: &mut Context<SnapShotStore>) {
        let landing = self
            .active
            .as_ref()
            .filter(|a| a.id == id)
            .and_then(|a| a.card.read(cx).flight.as_ref().map(|f| f.landed.clone()));
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            if let Some(landing) = landing {
                landing.wait().await;
            }
            let _ = this.update(cx, |store, cx| store.overlay_dismiss(&id, cx));
            reply.set(());
        })
        .detach();
    }

    pub fn dispose(&mut self, cx: &mut App) {
        if let Some(active) = self.active.take() {
            let _ = active.window.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(window) = self.flash.take() {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        self.animating.store(false, Ordering::Release);
    }
}

impl SnapShotStore {
    fn overlay_timeout(&mut self, id: &str, cx: &mut Context<Self>) {
        self.overlay_mut().timeout(id, cx);
    }

    fn close_flash(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        self.overlay_mut().close_flash(handle, cx);
    }

    fn overlay_dismiss(&mut self, id: &str, cx: &mut Context<Self>) {
        self.overlay_mut().dismiss(id, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{FLASH_PEAK, MAX_DURATION_MS, MIN_DURATION_MS, Rect, duration_ms, flash_opacity};

    #[test]
    fn farther_flights_take_longer_within_bounds() {
        let at = |x: f64| Rect::new(x, 0., 100., 100.);
        assert!((duration_ms(at(0.), at(0.)) - MIN_DURATION_MS).abs() < 1e-9);
        assert!(duration_ms(at(0.), at(1_000.)) > duration_ms(at(0.), at(100.)));
        assert!(duration_ms(at(0.), at(1e9)) <= MAX_DURATION_MS);
    }

    #[test]
    fn the_flash_holds_then_fades_out() {
        assert!((flash_opacity(0.) - FLASH_PEAK).abs() < 1e-6);
        assert!(flash_opacity(1.).abs() < 1e-3);
        assert!(flash_opacity(0.5) < FLASH_PEAK);
    }
}
