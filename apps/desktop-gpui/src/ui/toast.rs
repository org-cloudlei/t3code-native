//! The toast stack: `ui/toast.tsx`'s `Toasts` at `top-right`, over Base UI's toast store. The
//! newest toast leads; older ones peek 12px below it, a step smaller, and hovering the stack
//! spreads it out. Moves are the web's CSS transitions, run as finite tweens.

use super::widgets::{Typography, lucide, tip};
use crate::model::toast::{self, Pose, PoseInput, Toast, ToastId, ToastKind};
use crate::state::{Route, Stores};
use crate::theme;
use crate::theme::color::{Color, Oklch};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The exit transition a closing toast waits out before it leaves the store.
const EXIT: Duration = Duration::from_millis(500);
/// Between dialogs (10) and popups (`POPUP_PRIORITY`, 100), like the web's `z-100` viewport.
const TOAST_PRIORITY: usize = 50;
/// How long a copied error shows its check (`useCopyToClipboard`).
const COPIED: Duration = Duration::from_secs(2);

pub struct ToastEntry {
    pub id: ToastId,
    pub toast: Toast,
    /// Closing: it slides out and leaves once the transition ends.
    pub ending: bool,
}

/// A timer that can stop and pick up where it left off.
struct Countdown {
    remaining: Duration,
    since: Option<Instant>,
    task: Option<Task<()>>,
}

impl Countdown {
    fn new(duration: Duration) -> Self {
        Self {
            remaining: duration,
            since: None,
            task: None,
        }
    }

    fn run(&mut self, on: bool, id: ToastId, cx: &mut Context<ToastStore>) {
        match (on, self.since) {
            (true, None) => {
                self.since = Some(cx.background_executor().now());
                let remaining = self.remaining;
                self.task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(remaining).await;
                    let _ = this.update(cx, |store, cx| store.close(id, cx));
                }));
            }
            (false, Some(since)) => {
                let elapsed = cx
                    .background_executor()
                    .now()
                    .saturating_duration_since(since);
                self.remaining = self.remaining.saturating_sub(elapsed);
                self.since = None;
                self.task = None;
            }
            _ => {}
        }
    }
}

/// Base UI's `ToastStore`: toasts newest first, their timers, and whether the stack is open.
pub struct ToastStore {
    entries: Vec<ToastEntry>,
    next: ToastId,
    hovering: bool,
    /// The pointer left while a toast was closing; the stack stays open until it is gone.
    leave_pending: bool,
    window_active: bool,
    active_thread: Option<String>,
    /// `timeout`s, which stop while the stack is hovered or the window is in the background.
    timers: HashMap<ToastId, Countdown>,
    /// `dismissAfterVisibleMs`, which counts only while the toast is on screen in a focused window.
    visible: HashMap<ToastId, Countdown>,
    removals: HashMap<ToastId, Task<()>>,
}

impl ToastStore {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            next: 0,
            hovering: false,
            leave_pending: false,
            window_active: true,
            active_thread: None,
            timers: HashMap::new(),
            visible: HashMap::new(),
            removals: HashMap::new(),
        }
    }

    pub fn entries(&self) -> &[ToastEntry] {
        &self.entries
    }

    pub fn add(&mut self, toast: Toast, cx: &mut Context<Self>) -> ToastId {
        self.next += 1;
        let id = self.next;
        if let Some(timeout) = toast.timer() {
            self.timers.insert(id, Countdown::new(timeout));
        }
        if let Some(after) = toast.dismiss_after_visible.filter(|d| !d.is_zero()) {
            self.visible.insert(id, Countdown::new(after));
        }
        self.entries.insert(
            0,
            ToastEntry {
                id,
                toast,
                ending: false,
            },
        );
        self.sync(cx);
        cx.notify();
        id
    }

    /// `toastManager.update`: new content in place, keeping the toast's timers.
    pub fn update(&mut self, id: ToastId, toast: Toast, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id && !e.ending) {
            entry.toast = toast;
            cx.notify();
        }
    }

    /// `closeToast`: a closing toast slides out, then leaves.
    pub fn close(&mut self, id: ToastId, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == id && !e.ending) else {
            return;
        };
        entry.ending = true;
        self.timers.remove(&id);
        self.visible.remove(&id);
        if self.entries.iter().all(|e| e.ending) {
            self.hovering = false;
            self.leave_pending = false;
        }
        self.removals.insert(
            id,
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(EXIT).await;
                let _ = this.update(cx, |store, cx| store.remove(id, cx));
            }),
        );
        self.sync(cx);
        cx.notify();
    }

    fn remove(&mut self, id: ToastId, cx: &mut Context<Self>) {
        self.entries.retain(|e| e.id != id);
        self.removals.remove(&id);
        if self.leave_pending && !self.entries.iter().any(|e| e.ending) {
            self.leave_pending = false;
            self.hovering = false;
        }
        self.sync(cx);
        cx.notify();
    }

    /// The viewport's `mouseenter` / `mouseleave`; leaving waits for closing toasts.
    pub fn set_hovering(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.leave_pending = false;
            if self.hovering {
                return;
            }
            self.hovering = true;
        } else if !self.hovering {
            return;
        } else if self.entries.iter().any(|e| e.ending) {
            self.leave_pending = true;
            return;
        } else {
            self.hovering = false;
        }
        self.sync(cx);
        cx.notify();
    }

    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.window_active != active {
            self.window_active = active;
            self.sync(cx);
        }
    }

    pub fn set_active_thread(&mut self, thread: Option<String>, cx: &mut Context<Self>) {
        if self.active_thread != thread {
            self.active_thread = thread;
            // Leaving every shown toast behind ends the hover no `mouseleave` will report.
            let shown = self.entries.iter().any(|e| {
                toast::shows_on(e.toast.thread_id.as_deref(), self.active_thread.as_deref())
            });
            if !shown {
                self.hovering = false;
                self.leave_pending = false;
            }
            self.sync(cx);
            cx.notify();
        }
    }

    /// Starts and stops the timers for the stack's state.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let paused = self.hovering || !self.window_active;
        for (id, countdown) in &mut self.timers {
            countdown.run(!paused, *id, cx);
        }
        for (id, countdown) in &mut self.visible {
            let shown = self.entries.iter().any(|e| {
                e.id == *id
                    && toast::shows_on(e.toast.thread_id.as_deref(), self.active_thread.as_deref())
            });
            countdown.run(self.window_active && shown, *id, cx);
        }
    }
}

/// The thread a route shows, as `useActiveThreadRefFromRoute` reads it.
fn route_thread(route: &Route) -> Option<String> {
    match route {
        Route::Thread(id) => Some(id.clone()),
        _ => None,
    }
}

/// A black CSS `box-shadow`. GPUI blurs by `blur_radius` as the Gaussian's sigma; CSS blur radii
/// are two sigmas.
fn css_shadow(alpha: f32, y: f32, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color: hsla(0., 0., 0., alpha),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur / 2.),
        spread_radius: px(spread),
        inset: false,
    }
}

/// `text-success` and `text-info`; palettes keep Tailwind's emerald and blue.
pub fn success_color() -> Hsla {
    Color::opaque(Oklch::new(0.696, 0.17, 162.48))
        .painted()
        .hsla()
}

pub fn info_color() -> Hsla {
    Color::opaque(Oklch::new(0.623, 0.214, 259.815))
        .painted()
        .hsla()
}

#[derive(Clone, Copy)]
enum Ease {
    /// `cubic-bezier(.22,1,.36,1)`, the stack's transform.
    Out,
    /// CSS `ease`.
    Css,
    /// Tailwind's default `cubic-bezier(0.4, 0, 0.2, 1)`.
    Standard,
}

impl Ease {
    fn at(self, progress: f32) -> f32 {
        match self {
            Ease::Out => toast::cubic_bezier(0.22, 1., 0.36, 1., progress),
            Ease::Css => toast::cubic_bezier(0.25, 0.1, 0.25, 1., progress),
            Ease::Standard => toast::cubic_bezier(0.4, 0., 0.2, 1., progress),
        }
    }
}

/// One animated property, like a CSS transition: a new target starts from where it is now.
#[derive(Clone, Copy)]
struct Track {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
    ease: Ease,
}

impl Track {
    fn at(value: f32, now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            duration: Duration::ZERO,
            ease: Ease::Css,
        }
    }

    fn value(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed >= self.duration {
            return self.to;
        }
        let progress = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        self.from + (self.to - self.from) * self.ease.at(progress)
    }

    fn moving(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) < self.duration && self.from != self.to
    }

    fn set(&mut self, to: f32, now: Instant, duration: Duration, ease: Ease) {
        if (to - self.to).abs() > 0.01 {
            *self = Self {
                from: self.value(now),
                to,
                start: now,
                duration,
                ease,
            };
        }
    }
}

/// `transform .5s cubic-bezier(.22,1,.36,1), opacity .5s, height .15s`, and the content's
/// `transition-opacity duration-250`.
struct Motion {
    x: Track,
    y: Track,
    scale: Track,
    opacity: Track,
    height: Track,
    content: Track,
    forced_height: bool,
}

impl Motion {
    fn at(pose: Pose, now: Instant) -> Self {
        Self {
            x: Track::at(pose.x, now),
            y: Track::at(pose.y, now),
            scale: Track::at(pose.scale, now),
            opacity: Track::at(pose.opacity, now),
            height: Track::at(pose.height, now),
            content: Track::at(pose.content, now),
            forced_height: pose.forced_height,
        }
    }

    fn aim(&mut self, pose: Pose, now: Instant) {
        let transform = Duration::from_millis(500);
        self.x.set(pose.x, now, transform, Ease::Out);
        self.y.set(pose.y, now, transform, Ease::Out);
        self.scale.set(pose.scale, now, transform, Ease::Out);
        self.opacity.set(pose.opacity, now, transform, Ease::Css);
        self.content.set(
            pose.content,
            now,
            Duration::from_millis(250),
            Ease::Standard,
        );
        // CSS cannot animate to or from `height: auto`.
        if self.forced_height && pose.forced_height {
            self.height
                .set(pose.height, now, Duration::from_millis(150), Ease::Css);
        } else {
            self.height = Track::at(pose.height, now);
        }
        self.forced_height = pose.forced_height;
    }

    /// A drag moves the toast with no transition.
    fn snap(&mut self, pose: Pose, now: Instant) {
        let content = self.content;
        *self = Self::at(pose, now);
        self.content = content;
        self.content.set(
            pose.content,
            now,
            Duration::from_millis(250),
            Ease::Standard,
        );
    }

    fn now(&self, now: Instant) -> Pose {
        Pose {
            x: self.x.value(now),
            y: self.y.value(now),
            scale: self.scale.value(now),
            opacity: self.opacity.value(now),
            height: self.height.value(now),
            forced_height: self.forced_height,
            content: self.content.value(now),
        }
    }

    fn moving(&self, now: Instant) -> bool {
        [
            self.x,
            self.y,
            self.scale,
            self.opacity,
            self.height,
            self.content,
        ]
        .iter()
        .any(|track| track.moving(now))
    }
}

/// Base UI's `swipeDirection` for a top-right stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwipeDirection {
    Right,
    Up,
}

impl SwipeDirection {
    const ALLOWED: [SwipeDirection; 2] = [SwipeDirection::Right, SwipeDirection::Up];

    /// `getDisplacement`.
    fn displacement(self, dx: f32, dy: f32) -> f32 {
        match self {
            SwipeDirection::Right => dx,
            SwipeDirection::Up => -dy,
        }
    }
}

/// `SWIPE_THRESHOLD` and `REVERSE_CANCEL_THRESHOLD`.
const SWIPE_THRESHOLD: f32 = 40.;
const REVERSE_CANCEL: f32 = 10.;

/// A drag on a toast (`ToastRoot`'s pointer handlers): it follows the pointer along one axis,
/// damped the ways it cannot be swiped, and dismisses past 40px.
struct Swipe {
    id: ToastId,
    start: Option<Point<Pixels>>,
    last: Point<Pixels>,
    baseline: Point<Pixels>,
    horizontal: Option<bool>,
    intended: Option<SwipeDirection>,
    max: f32,
    cancelled: bool,
    offset: (f32, f32),
}

impl Swipe {
    fn new(id: ToastId, at: Point<Pixels>) -> Self {
        Self {
            id,
            start: None,
            last: at,
            baseline: at,
            horizontal: None,
            intended: None,
            max: 0.,
            cancelled: false,
            offset: (0., 0.),
        }
    }

    fn moved(&mut self, at: Point<Pixels>) {
        let start = *self.start.get_or_insert(at);
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let (moved_x, moved_y) = (x - f32::from(self.last.x), y - f32::from(self.last.y));
        self.last = at;
        let (base_x, base_y) = (f32::from(self.baseline.x), f32::from(self.baseline.y));
        if (moved_y < 0. && y > base_y) || (moved_y > 0. && y < base_y) {
            self.baseline.y = at.y;
        }
        if (moved_x < 0. && x > base_x) || (moved_x > 0. && x < base_x) {
            self.baseline.x = at.x;
        }
        let (dx, dy) = (x - f32::from(start.x), y - f32::from(start.y));
        let (cancel_dx, cancel_dy) = (
            x - f32::from(self.baseline.x),
            y - f32::from(self.baseline.y),
        );
        if self.horizontal.is_none() && dx.hypot(dy) >= 1. {
            self.horizontal = Some(dx.abs() > dy.abs());
        }
        match self.intended {
            None => {
                let candidate = match self.horizontal {
                    Some(true) => (dx > 0.).then_some(SwipeDirection::Right),
                    Some(false) => (dy < 0.).then_some(SwipeDirection::Up),
                    None if dx.abs() >= dy.abs() => (dx > 0.).then_some(SwipeDirection::Right),
                    None => (dy < 0.).then_some(SwipeDirection::Up),
                };
                if let Some(direction) = candidate {
                    self.intended = Some(direction);
                    self.max = direction.displacement(dx, dy);
                }
            }
            Some(direction) => {
                let current = direction.displacement(cancel_dx, cancel_dy);
                if current > SWIPE_THRESHOLD {
                    self.cancelled = false;
                } else if self.max - current >= REVERSE_CANCEL {
                    self.cancelled = true;
                }
            }
        }
        // `applyDirectionalDamping`: left and down only stretch.
        let damp = |d: f32| d.signum() * d.abs().sqrt();
        let damped_x = if dx < 0. { damp(dx) } else { dx };
        let damped_y = if dy > 0. { damp(dy) } else { dy };
        self.offset = (
            if self.horizontal == Some(false) {
                0.
            } else {
                damped_x
            },
            if self.horizontal == Some(true) {
                0.
            } else {
                damped_y
            },
        );
    }

    /// `handleSwipeEnd`: the direction it was swiped away in, if it was.
    fn dismissal(&self) -> Option<SwipeDirection> {
        if self.cancelled {
            return None;
        }
        SwipeDirection::ALLOWED.into_iter().find(|direction| {
            direction.displacement(self.offset.0, self.offset.1) > SWIPE_THRESHOLD
        })
    }
}

pub struct ToastStack {
    stores: Stores,
    swipe: Option<Swipe>,
    /// Toasts swiped away, with the way and how far, which their exit continues.
    swiped: HashMap<ToastId, (SwipeDirection, (f32, f32))>,
    motions: HashMap<ToastId, Motion>,
    /// What the last frame drew; a toast shown again (its thread reopened) does not slide in.
    drawn: HashSet<ToastId>,
    /// Each toast's natural height, measured as it paints (`--toast-height`).
    heights: Rc<RefCell<HashMap<ToastId, f32>>>,
    /// The front toast's height while a new front toast is still unmeasured.
    frontmost: f32,
    /// The toast whose error was just copied, shown with a check.
    copied: Option<(ToastId, Task<()>)>,
    _subscriptions: Vec<Subscription>,
}

impl ToastStack {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let active = route_thread(&stores.nav.read(cx).route);
        let focused = window.is_window_active();
        stores.toasts.update(cx, |store, cx| {
            store.set_active_thread(active, cx);
            store.set_window_active(focused, cx);
        });
        let subscriptions = vec![
            cx.observe(&stores.toasts, |_, _, cx| cx.notify()),
            cx.observe(&stores.nav, |this, nav, cx| {
                let active = route_thread(&nav.read(cx).route);
                this.stores
                    .toasts
                    .update(cx, |store, cx| store.set_active_thread(active, cx));
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                this.stores
                    .toasts
                    .update(cx, |store, cx| store.set_window_active(active, cx));
            }),
        ];
        Self {
            stores,
            swipe: None,
            swiped: HashMap::new(),
            motions: HashMap::new(),
            drawn: HashSet::new(),
            heights: Rc::default(),
            frontmost: 0.,
            copied: None,
            _subscriptions: subscriptions,
        }
    }

    /// `CopyErrorButton`: copies quietly and shows a check for two seconds.
    fn copy(&mut self, id: ToastId, text: SharedString, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        let reset = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((id, reset));
        cx.notify();
    }

    fn icon(toast: &Toast, cx: &App) -> Option<Div> {
        let slot = || {
            div()
                .h(px(20.))
                .w(px(16.))
                .flex_none()
                .flex()
                .items_center()
        };
        if let Some((icon, color)) = toast.leading_icon {
            return Some(
                slot()
                    .justify_center()
                    .child(lucide(icon).size(px(16.)).text_color(color(cx))),
            );
        }
        let theme = cx.theme();
        let (icon, color) = match toast.kind? {
            ToastKind::Error => (Lucide::CircleAlert, theme.danger),
            ToastKind::Info => (Lucide::Info, info_color()),
            ToastKind::Success => (Lucide::CircleCheck, success_color()),
            ToastKind::Warning => (Lucide::TriangleAlert, theme::extra(cx).warning),
            // The web's spinner turns forever; a still one keeps the window from repainting.
            ToastKind::Loading => (Lucide::LoaderCircle, theme.popover_foreground.opacity(0.8)),
        };
        Some(slot().child(lucide(icon).size(px(16.)).text_color(color)))
    }

    /// `Toast.Content` with `ToastBodyContent`, at the toast's full width.
    /// A toast behind the front one keeps its controls asleep (`pointer-events-none`).
    fn content(
        &self,
        id: ToastId,
        toast: &Toast,
        width: f32,
        interactive: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let stacked = toast.stacks_action();
        let trailing = toast.has_trailing();
        let title = h_flex()
            .min_w_0()
            .items_start()
            .gap_2()
            .when(!stacked && !trailing, |h| h.pr_6())
            .children(Self::icon(toast, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .child(toast.title.clone()),
            );
        let description = toast.description.clone().map(|text| {
            div()
                .min_w_0()
                .text_color(theme.muted_foreground)
                .when(toast.clamps_description(), |d| {
                    d.line_clamp(4).text_ellipsis()
                })
                .child(text)
        });
        let body = v_flex()
            .min_w_0()
            .gap(px(2.))
            .map(|b| if stacked { b.pr_5() } else { b.flex_1() })
            .child(title)
            .children(description);
        let controls = trailing.then(|| {
            h_flex()
                .gap_1p5()
                .map(|h| {
                    if stacked {
                        h.w_full().justify_end()
                    } else {
                        h.flex_none()
                    }
                })
                .children(toast.copy_text().cloned().map(|text| {
                    let copied = self
                        .copied
                        .as_ref()
                        .is_some_and(|(copied, _)| *copied == id);
                    let label = if copied { crate::i18n::t("Copied error") } else { crate::i18n::t("Copy error") };
                    let muted = theme.muted_foreground;
                    div()
                        .id(SharedString::from(format!("toast-copy-{id}")))
                        .size(px(20.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .text_color(muted.opacity(0.8))
                        .when(interactive, |d| {
                            d.cursor_pointer()
                                .hover(move |s| s.text_color(muted))
                                .tooltip(tip(label))
                                // Buttons never start a swipe.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.copy(id, text.clone(), cx);
                                }))
                        })
                        .child(if copied {
                            lucide(Lucide::Check)
                                .size(px(12.))
                                .text_color(success_color())
                        } else {
                            lucide(Lucide::Copy).size(px(12.))
                        })
                }))
                .children(toast.extra_actions.iter().enumerate().map(|(index, (label, run))| {
                    let hover = theme.accent.opacity(0.5);
                    div()
                        .id(SharedString::from(format!("toast-extra-{id}-{index}")))
                        .flex_none()
                        .h(px(24.))
                        .px(px(7.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.input)
                        .bg(theme.popover)
                        .text_color(theme.foreground)
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .whitespace_nowrap()
                        .map(|d| match run.clone().filter(|_| interactive) {
                            Some(run) => d
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    run(id, window, cx);
                                }),
                            None => d.when(run.is_none(), |d| d.opacity(0.64)),
                        })
                        .child(label.clone())
                }))
                .children(toast.action.clone().map(|(label, run)| {
                    let primary = theme.primary;
                    let hover = super::popup::glass(cx).blend(primary.opacity(0.9));
                    div()
                        .id(SharedString::from(format!("toast-action-{id}")))
                        .flex_none()
                        .h(px(24.))
                        .px(px(7.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(primary)
                        .bg(primary)
                        .text_color(theme.primary_foreground)
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .whitespace_nowrap()
                        .shadow(vec![
                            BoxShadow {
                                color: primary.opacity(0.24),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(2.),
                                spread_radius: px(0.),
                                inset: false,
                            },
                            BoxShadow {
                                color: white().opacity(0.16),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(0.),
                                spread_radius: px(0.),
                                inset: true,
                            },
                        ])
                        .when(interactive, |d| {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    run(id, window, cx);
                                })
                        })
                        .child(label)
                }))
        });
        let content = if stacked {
            v_flex().gap_2().py(px(10.)).pl(px(14.)).pr(px(14.))
        } else {
            h_flex()
                .py_3()
                .pl(px(14.))
                .pr(px(if trailing { 24. } else { 14. }))
                .justify_between()
                .gap_1p5()
        };
        content
            .w(px(width - 2.))
            .min_h_0()
            .tw_sm()
            .text_color(theme.popover_foreground)
            .child(body)
            .children(controls)
    }
}

impl Render for ToastStack {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let store = self.stores.toasts.read(cx);
        let active = store.active_thread.clone();
        let expanded = store.hovering;
        let all_limited =
            toast::limited(&store.entries.iter().map(|e| e.ending).collect::<Vec<_>>());
        let shown: Vec<(ToastId, Toast, bool, bool)> = store
            .entries
            .iter()
            .zip(all_limited)
            .filter(|(e, _)| toast::shows_on(e.toast.thread_id.as_deref(), active.as_deref()))
            .map(|(e, limited)| (e.id, e.toast.clone(), e.ending, limited))
            .collect();
        let shown_ids: HashSet<ToastId> = shown.iter().map(|(id, ..)| *id).collect();
        self.motions.retain(|id, _| shown_ids.contains(id));
        self.swiped.retain(|id, _| shown_ids.contains(id));
        self.heights
            .borrow_mut()
            .retain(|id, _| shown_ids.contains(id));
        let drawn = std::mem::take(&mut self.drawn);
        if shown.is_empty() {
            return div().into_any_element();
        }

        let viewport = window.viewport_size();
        // `--toast-inset`: 1rem, 2rem from `sm` up.
        let inset = if f32::from(viewport.width) >= 640. {
            32.
        } else {
            16.
        };
        let width = (f32::from(viewport.width) - inset * 2.).clamp(0., toast::MAX_WIDTH);
        let left = f32::from(viewport.width) - inset - width;
        let top = super::chrome::top_bar() + inset;

        let measured = self.heights.borrow().clone();
        // One line of text until the first paint measures a new toast.
        let fallback = if self.frontmost > 0. {
            self.frontmost
        } else {
            46.
        };
        let natural: Vec<f32> = shown
            .iter()
            .map(|(id, ..)| measured.get(id).copied().unwrap_or(fallback))
            .collect();
        let (frontmost, slots) = toast::layout(
            &shown
                .iter()
                .zip(&natural)
                .map(|((_, _, ending, _), height)| (if *ending { 0. } else { *height }, *ending))
                .collect::<Vec<_>>(),
        );
        if frontmost > 0. {
            self.frontmost = frontmost;
        }
        let frontmost = self.frontmost;

        let mut moving = false;
        let mut region_bottom: f32 = 0.;
        let mut placed = Vec::with_capacity(shown.len());
        for (position, ((id, toast, ending, limited), slot)) in shown.iter().zip(&slots).enumerate()
        {
            let input = |starting| PoseInput {
                slot: *slot,
                count: shown.len(),
                frontmost,
                height: natural[position],
                expanded,
                starting,
                ending: *ending,
                limited: *limited,
                width,
                inset,
            };
            let mut target = toast::pose(&input(false));
            let dragged = self
                .swipe
                .as_ref()
                .filter(|swipe| swipe.id == *id && !*ending);
            if let Some(swipe) = dragged {
                target.x += swipe.offset.0;
                target.y += swipe.offset.1;
            }
            // The swiped-away exit carries on from where the drag let go.
            if *ending && let Some((direction, (dx, dy))) = self.swiped.get(id) {
                match direction {
                    SwipeDirection::Right => target.x = dx + width + inset,
                    SwipeDirection::Up => {
                        target.x = 0.;
                        target.y = dy - natural[position] - inset;
                    }
                }
            }
            if !*ending && !*limited {
                region_bottom = region_bottom.max(target.y + target.height * target.scale);
            }
            if !drawn.contains(id)
                && let Some(motion) = self.motions.get_mut(id)
            {
                // Shown again after its thread was away: it appears where it rests.
                *motion = Motion::at(target, now);
            }
            let motion = self
                .motions
                .entry(*id)
                .or_insert_with(|| Motion::at(toast::pose(&input(true)), now));
            if dragged.is_some() {
                motion.snap(target, now);
            } else {
                motion.aim(target, now);
            }
            moving |= motion.moving(now);
            placed.push((position, slot.index, *id, toast.clone(), motion.now(now)));
            self.drawn.insert(*id);
        }
        if moving {
            window.request_animation_frame();
        }
        // Higher `--toast-index` paints first; among equals, the later toast paints on top.
        placed.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

        let theme = cx.theme().clone();
        let glass_border = super::popup::glass_border(cx);
        let view = cx.entity_id();
        let mut layer = div().absolute().inset_0().child(
            // The viewport: hovering it opens the stack and holds the timers, and it keeps the
            // pointer off the page beneath (`after:` strips bridge the gaps between toasts).
            div()
                .id("toast-viewport")
                .absolute()
                .left(px(left))
                .top(px(top - 5.))
                .w(px(width + 5.))
                .h(px(region_bottom + 5. + toast::GAP + 1.))
                .occlude()
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    let hovered = *hovered;
                    this.stores
                        .toasts
                        .update(cx, |store, cx| store.set_hovering(hovered, cx));
                })),
        );
        for (_, _, id, toast, pose) in placed {
            let scale = pose.scale;
            let place = |x: f32, y: f32| {
                (
                    left + pose.x + width / 2. + scale * (x - width / 2.),
                    top + pose.y + scale * y,
                )
            };
            let (card_left, card_top) = place(0., 0.);
            let shell = div()
                .id(SharedString::from(format!("toast-{id}")))
                .absolute()
                .left(px(card_left))
                .top(px(card_top))
                .w(px(width * scale))
                .h(px(pose.height * scale))
                .rounded(px(8. * scale))
                .border_1()
                .border_color(glass_border)
                .map(|d| super::popup::glass_backdrop(d, cx))
                // `shadow-xl shadow-black/25`.
                .shadow(vec![
                    css_shadow(0.25, 20., 25., -5.),
                    css_shadow(0.25, 8., 10., -6.),
                ])
                .when(pose.opacity < 1., |d| d.opacity(pose.opacity));
            let (content_left, content_top) = place(1., 1.);
            let heights = self.heights.clone();
            let content = self
                .content(id, &toast, width, pose.content > 0.5, cx)
                .absolute()
                .left(px(content_left))
                .top(px(content_top))
                .when(pose.content * pose.opacity < 1., |d| {
                    d.opacity(pose.content * pose.opacity)
                })
                .child(
                    canvas(
                        move |bounds, window, _| {
                            let height = f32::from(bounds.size.height) + 2.;
                            let mut heights = heights.borrow_mut();
                            if heights
                                .get(&id)
                                .is_none_or(|old| (old - height).abs() > 0.5)
                            {
                                heights.insert(id, height);
                                window.on_next_frame(move |_, cx| cx.notify(view));
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                );
            let (orb_left, orb_top) = place(width - 19., -5.);
            let stores = self.stores.clone();
            let muted = theme.muted_foreground;
            let foreground = theme.foreground;
            let popover = theme.popover;
            let orb = div()
                .id(SharedString::from(format!("toast-dismiss-{id}")))
                .absolute()
                .left(px(orb_left))
                .top(px(orb_top))
                .size(px(24. * scale))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .bg(theme.background.blend(popover.opacity(0.92)))
                // `shadow-sm`.
                .shadow(vec![
                    css_shadow(0.1, 1., 3., 0.),
                    css_shadow(0.1, 1., 2., -1.),
                ])
                .text_color(muted)
                .cursor_pointer()
                .hover(move |s| s.bg(popover).text_color(foreground))
                .when(pose.opacity < 1., |d| d.opacity(pose.opacity))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    stores.close_toast(id, cx);
                })
                .child(lucide(Lucide::X).size(px(12. * scale)));
            let shell = shell.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    // The topmost toast takes the press, not the ones stacked beneath it.
                    cx.stop_propagation();
                    this.swipe = Some(Swipe::new(id, event.position));
                    this.stores
                        .toasts
                        .update(cx, |store, cx| store.set_hovering(true, cx));
                    cx.notify();
                }),
            );
            layer = layer.child(shell).child(content).child(orb);
        }
        if self.swipe.is_some() {
            // Pointer capture: the drag follows the pointer anywhere in the window.
            layer = layer.child(
                div()
                    .id("toast-swipe")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if let Some(swipe) = &mut this.swipe {
                            swipe.moved(event.position);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, cx| {
                            let Some(swipe) = this.swipe.take() else {
                                return;
                            };
                            if let Some(direction) = swipe.dismissal() {
                                this.swiped.insert(swipe.id, (direction, swipe.offset));
                                this.stores.close_toast(swipe.id, cx);
                            }
                            cx.notify();
                        }),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .child(deferred(layer).with_priority(TOAST_PRIORITY))
            .into_any_element()
    }
}
