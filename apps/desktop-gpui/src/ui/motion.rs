//! Panel animations (`panelAnimations.ts`): the sidebar, the inline right panel and the
//! terminal drawer open and close over the setting's duration with CSS `ease-out`, and snap
//! while it is 0. A run is a one-shot GPUI animation, which stops asking for frames when it
//! ends; one timer then drops the closed panel (`usePanelPresence`). Nothing repaints at rest.

use gpui_kit::*;
use std::time::Duration;

/// `panelAnimationDurationMs`, or `None` while animations are off.
pub fn duration(cx: &App) -> Option<Duration> {
    let stores = crate::state::Stores::get(cx);
    let prefs = &stores.prefs.read(cx).prefs;
    let ms = crate::ui::settings::client_value(prefs, "panelAnimationDurationMs")
        .as_f64()
        .unwrap_or(0.)
        .clamp(0., 400.);
    (ms > 0. && !cx.reduce_motion()).then(|| Duration::from_millis(ms as u64))
}

/// CSS `ease-out`, `cubic-bezier(0, 0, 0.58, 1)`.
pub fn ease_out(t: f32) -> f32 {
    cubic_bezier(0.58, t)
}

/// `cubic-bezier(0, 0, x2, 1)` at `t`: solves the curve's x for its parameter by bisection.
fn cubic_bezier(x2: f32, t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    // x(s) = 3(1-s)s² x2 + s³ and y(s) = 3(1-s)s² + s³, with both first control points at 0.
    let x = |s: f32| 3. * (1. - s) * s * s * x2 + s * s * s;
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.;
        if x(mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let s = (lo + hi) / 2.;
    3. * (1. - s) * s * s + s * s * s
}

/// An opening or closing in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    id: u64,
    opening: bool,
    duration: Duration,
}

/// Whether a panel is open, and the run that moves it there.
#[derive(Default)]
pub struct Presence {
    open: bool,
    /// What the panel belongs to (a thread). Moving to another snaps, as navigating does
    /// (`usePanelNavigationSuppression`).
    scope: Option<SharedString>,
    run: Option<Run>,
    runs: u64,
    /// The first frame shows the panel where it is, as the web's first paint does.
    seen: bool,
}

impl Presence {
    /// Follows `open` in `scope` and returns the run to draw, if any. A change starts a run when
    /// animations are on; `own` finds this presence in the view, for the timer that ends it.
    pub fn update<V: 'static>(
        &mut self,
        open: bool,
        scope: Option<SharedString>,
        own: fn(&mut V) -> &mut Presence,
        cx: &mut Context<V>,
    ) -> Option<Run> {
        let same_scope = std::mem::replace(&mut self.seen, true) && self.scope == scope;
        if open != self.open || !same_scope {
            let was_open = self.open;
            self.open = open;
            self.scope = scope;
            self.run = None;
            if let Some(duration) = duration(cx).filter(|_| same_scope && open != was_open) {
                self.runs += 1;
                let id = self.runs;
                self.run = Some(Run {
                    id,
                    opening: open,
                    duration,
                });
                cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(duration).await;
                    let _ = view.update(cx, |view, cx| {
                        let presence = own(view);
                        if presence.run.is_some_and(|run| run.id == id) {
                            presence.run = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        self.run
    }

    /// Open, or still closing.
    pub fn present(&self) -> bool {
        self.open || self.run.is_some()
    }
}

/// Draws `element` through `run`: `apply` gets how open the panel is, from 0 to 1.
pub fn animate<E: IntoElement + 'static>(
    element: E,
    name: &'static str,
    run: Option<Run>,
    apply: impl Fn(E, f32) -> E + 'static,
) -> AnyElement {
    match run {
        None => element.into_any_element(),
        Some(run) => element
            .with_animation(
                ElementId::NamedInteger(name.into(), run.id),
                Animation::new(run.duration).with_easing(ease_out),
                move |element, t| apply(element, if run.opening { t } else { 1. - t }),
            )
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::ease_out;

    #[test]
    fn ease_out_follows_the_css_curve() {
        assert!(ease_out(0.).abs() < 1e-5);
        assert!((ease_out(1.) - 1.).abs() < 1e-5);
        // `cubic-bezier(0, 0, 0.58, 1)` at 25%, 50% and 75% of the duration.
        for (t, want) in [(0.25, 0.3781), (0.5, 0.6846), (0.75, 0.9065)] {
            assert!((ease_out(t) - want).abs() < 2e-3, "{t}: {}", ease_out(t));
        }
    }
}
