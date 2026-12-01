//! Toasts: what one says and does (`ThreadToastData`, `stackedThreadToast`), and where the stack
//! puts it (`apps/web/src/components/ui/toast.tsx`, `toast.logic.ts`, and Base UI's toast store).

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::{App, Hsla, SharedString, Window};
use std::rc::Rc;
use std::time::Duration;

pub type ToastId = u64;

/// A toast's `type`: its icon, and whether it times out (`loading` never does). Every web type
/// is here, whether or not a native caller raises it yet.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Warning,
    Error,
    Loading,
}

/// `Toast.Provider`'s defaults: five seconds, and three toasts at once.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
pub const LIMIT: usize = 3;

/// `--toast-gap` and `--toast-peek`.
pub const GAP: f32 = 12.;
pub const PEEK: f32 = 12.;
/// `max-w-90`.
pub const MAX_WIDTH: f32 = 360.;
/// `ERROR_DESCRIPTION_CLAMP_MIN_CHARS`.
const CLAMP_CHARS: usize = 180;

/// A color read from the theme when the toast paints.
pub type ThemeColor = fn(&App) -> Hsla;

/// Runs on the action button with the toast's id; the toast stays unless it closes itself.
pub type ToastAction = Rc<dyn Fn(ToastId, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct Toast {
    pub kind: Option<ToastKind>,
    pub title: SharedString,
    pub description: Option<SharedString>,
    /// `timeout`; zero keeps the toast until it is dismissed.
    pub timeout: Duration,
    /// `dismissAfterVisibleMs`: closes after this long on screen in a focused window.
    pub dismiss_after_visible: Option<Duration>,
    /// `data.threadId`: shown only while that thread is open.
    pub thread_id: Option<String>,
    pub action: Option<(SharedString, ToastAction)>,
    /// `data.additionalActions` and `secondaryActionProps`: outline buttons before the action;
    /// a disabled one shows its label only.
    pub extra_actions: Vec<(SharedString, Option<ToastAction>)>,
    /// `actionLayout: "stacked-end"`: the action sits under the text, at the end.
    pub stacked: bool,
    pub hide_copy: bool,
    /// `data.leadingIcon` in place of the type's icon, colored from the theme.
    pub leading_icon: Option<(Lucide, ThemeColor)>,
}

impl Toast {
    pub fn new(kind: Option<ToastKind>, title: impl Into<SharedString>) -> Self {
        Self {
            kind,
            title: title.into(),
            description: None,
            timeout: DEFAULT_TIMEOUT,
            dismiss_after_visible: None,
            thread_id: None,
            action: None,
            extra_actions: Vec::new(),
            stacked: false,
            hide_copy: false,
            leading_icon: None,
        }
    }

    pub fn success(title: impl Into<SharedString>) -> Self {
        Self::new(Some(ToastKind::Success), title)
    }

    #[allow(dead_code)]
    pub fn info(title: impl Into<SharedString>) -> Self {
        Self::new(Some(ToastKind::Info), title)
    }

    pub fn warning(title: impl Into<SharedString>) -> Self {
        Self::new(Some(ToastKind::Warning), title)
    }

    pub fn error(title: impl Into<SharedString>) -> Self {
        Self::new(Some(ToastKind::Error), title)
    }

    #[allow(dead_code)]
    pub fn loading(title: impl Into<SharedString>) -> Self {
        Self::new(Some(ToastKind::Loading), title)
    }

    pub fn description(mut self, text: impl Into<SharedString>) -> Self {
        self.description = Some(text.into());
        self
    }

    /// `thrownErrorMessage(error) ?? "An error occurred."`.
    pub fn error_description(self, error: impl Into<String>) -> Self {
        let error = error.into();
        if error.trim().is_empty() {
            self.description(crate::i18n::t("An error occurred."))
        } else {
            self.description(error)
        }
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// `timeout: 0`.
    pub fn sticky(self) -> Self {
        self.timeout(Duration::ZERO)
    }

    pub fn secondary_action(
        mut self,
        label: impl Into<SharedString>,
        run: impl Fn(ToastId, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.extra_actions.push((label.into(), Some(Rc::new(run))));
        self
    }

    #[allow(dead_code)]
    pub fn dismiss_after_visible(mut self, after: Duration) -> Self {
        self.dismiss_after_visible = Some(after);
        self
    }

    pub fn thread(mut self, thread_id: impl Into<String>) -> Self {
        self.thread_id = Some(thread_id.into());
        self
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        run: impl Fn(ToastId, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label.into(), Rc::new(run)));
        self
    }

    /// An outline button before the action; `None` shows it disabled.
    pub fn extra_action(
        mut self,
        label: impl Into<SharedString>,
        run: Option<ToastAction>,
    ) -> Self {
        self.extra_actions.push((label.into(), run));
        self
    }

    pub fn stacked(mut self) -> Self {
        self.stacked = true;
        self
    }

    pub fn hide_copy(mut self) -> Self {
        self.hide_copy = true;
        self
    }

    pub fn leading_icon(mut self, icon: Lucide, color: ThemeColor) -> Self {
        self.leading_icon = Some((icon, color));
        self
    }

    /// `copyErrorText`: an error's description, offered for copying.
    pub fn copy_text(&self) -> Option<&SharedString> {
        self.description
            .as_ref()
            .filter(|_| self.kind == Some(ToastKind::Error) && !self.hide_copy)
    }

    /// `hasTrailingControls`.
    pub fn has_trailing(&self) -> bool {
        self.copy_text().is_some() || self.action.is_some() || !self.extra_actions.is_empty()
    }

    /// `stackedActionLayout`: only a toast with an action stacks it.
    pub fn stacks_action(&self) -> bool {
        self.stacked && self.action.is_some()
    }

    /// `errorDescriptionClampClass`: long error descriptions stop at four lines.
    pub fn clamps_description(&self) -> bool {
        self.kind == Some(ToastKind::Error)
            && self
                .description
                .as_ref()
                .is_some_and(|text| text.encode_utf16().count() >= CLAMP_CHARS)
    }

    /// Base UI schedules no timer for `loading` toasts or a zero timeout.
    pub fn timer(&self) -> Option<Duration> {
        (self.kind != Some(ToastKind::Loading) && !self.timeout.is_zero()).then_some(self.timeout)
    }
}

/// `shouldRenderThreadScopedToast`: a thread's toast shows only on that thread.
pub fn shows_on(thread_id: Option<&str>, active_thread: Option<&str>) -> bool {
    thread_id.is_none_or(|id| active_thread == Some(id))
}

/// `applyLimited`, over every toast newest first: the live ones past `LIMIT` hide.
pub fn limited(ending: &[bool]) -> Vec<bool> {
    let mut live = 0;
    ending
        .iter()
        .map(|&ending| {
            if ending {
                return false;
            }
            live += 1;
            live > LIMIT
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub index: usize,
    pub offset_y: f32,
}

/// `buildVisibleToastLayout`: a closing toast keeps its place among all toasts while the live
/// ones close ranks behind it. Heights are Base UI's measurements, zero once a toast closes.
pub fn layout(toasts: &[(f32, bool)]) -> (f32, Vec<Slot>) {
    let (mut full_index, mut full_offset, mut live_index, mut live_offset) = (0, 0., 0, 0.);
    let slots = toasts
        .iter()
        .map(|&(height, ending)| {
            let height = height.max(0.);
            let slot = if ending {
                Slot {
                    index: full_index,
                    offset_y: full_offset,
                }
            } else {
                let slot = Slot {
                    index: live_index,
                    offset_y: live_offset,
                };
                live_index += 1;
                live_offset += height;
                slot
            };
            full_index += 1;
            full_offset += height;
            slot
        })
        .collect();
    let frontmost = toasts
        .iter()
        .find(|(_, ending)| !ending)
        .map_or(0., |(height, _)| height.max(0.));
    (frontmost, slots)
}

/// Where a toast rests, relative to the viewport's top-left corner, as the `Toast.Root` classes
/// place it: x and y before scaling about the top center.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub opacity: f32,
    pub height: f32,
    /// The height is `--toast-calc-height`, not `auto`; CSS animates only between lengths.
    pub forced_height: bool,
    /// `Toast.Content`'s opacity: hidden on toasts behind the front one until the stack opens.
    pub content: f32,
}

pub struct PoseInput {
    pub slot: Slot,
    /// How many toasts the stack shows, closing ones included.
    pub count: usize,
    pub frontmost: f32,
    pub height: f32,
    pub expanded: bool,
    /// `data-starting-style`, the frame a toast mounts in.
    pub starting: bool,
    pub ending: bool,
    pub limited: bool,
    /// The toast's width, which `translateX(100%)` moves by, and `--toast-inset`.
    pub width: f32,
    pub inset: f32,
}

pub fn pose(input: &PoseInput) -> Pose {
    let index = input.slot.index as f32;
    let behind = input.slot.index > 0;
    let scale = (1. - index * 0.1).max(0.);
    let calc_height = if behind && !input.expanded {
        input.frontmost
    } else {
        input.frontmost.max(input.height)
    };
    let forced_height = behind && !input.expanded;
    let offset_y = input.slot.offset_y + index * GAP;
    let away = input.width + input.inset;
    let (x, y, scale) = if input.starting || (input.ending && !input.limited) {
        (away, offset_y, 1.)
    } else if input.expanded {
        (0., offset_y, 1.)
    } else {
        (0., index * PEEK + (1. - scale) * calc_height, scale)
    };
    let hide_content = behind && input.count > 1 && !input.expanded;
    Pose {
        x,
        y,
        scale,
        opacity: if input.ending || input.limited {
            0.
        } else {
            1.
        },
        height: if forced_height {
            input.frontmost
        } else {
            input.height
        },
        forced_height,
        content: if hide_content { 0. } else { 1. },
    }
}

/// CSS `cubic-bezier()`: solves x(t) = progress, returns y(t).
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, progress: f32) -> f32 {
    let progress = progress.clamp(0., 1.);
    let bezier = |a: f32, b: f32, t: f32| {
        let u = 1. - t;
        3. * u * u * t * a + 3. * u * t * t * b + t * t * t
    };
    let slope = |a: f32, b: f32, t: f32| {
        let u = 1. - t;
        3. * u * u * a + 6. * u * t * (b - a) + 3. * t * t * (1. - b)
    };
    let mut t = progress;
    for _ in 0..8 {
        let error = bezier(x1, x2, t) - progress;
        let d = slope(x1, x2, t);
        if error.abs() < 1e-5 || d.abs() < 1e-6 {
            break;
        }
        t = (t - error / d).clamp(0., 1.);
    }
    bezier(y1, y2, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(index: usize, offset_y: f32) -> PoseInput {
        PoseInput {
            slot: Slot { index, offset_y },
            count: 2,
            frontmost: 128.,
            height: 128.,
            expanded: false,
            starting: false,
            ending: false,
            limited: false,
            width: 360.,
            inset: 32.,
        }
    }

    #[test]
    fn closing_toasts_keep_their_place_but_not_their_rank() {
        let (frontmost, slots) = layout(&[(0., true), (96., false), (128., false)]);
        assert_eq!(frontmost, 96.);
        assert_eq!(
            slots[0],
            Slot {
                index: 0,
                offset_y: 0.
            }
        );
        assert_eq!(
            slots[1],
            Slot {
                index: 0,
                offset_y: 0.
            }
        );
        assert_eq!(
            slots[2],
            Slot {
                index: 1,
                offset_y: 96.
            }
        );
    }

    #[test]
    fn collapsed_toasts_peek_and_shrink_behind_the_front() {
        // The reference: the second toast's top edge at 72 + 12 + 0.1 * 128.
        let back = pose(&input(1, 128.));
        assert_eq!(back.scale, 0.9);
        assert!((back.y - 24.8).abs() < 1e-4);
        assert_eq!((back.height, back.content), (128., 0.));
        let front = pose(&input(0, 0.));
        assert_eq!((front.y, front.scale, front.content), (0., 1., 1.));
    }

    #[test]
    fn an_open_stack_spreads_by_height_and_gap() {
        let mut back = input(1, 128.);
        back.expanded = true;
        let pose = pose(&back);
        assert_eq!((pose.y, pose.scale, pose.content), (140., 1., 1.));
        assert!(!pose.forced_height);
    }

    #[test]
    fn toasts_slide_in_and_out_from_the_right() {
        let mut new = input(0, 0.);
        new.starting = true;
        assert_eq!(pose(&new).x, 392.);
        let mut closing = input(1, 128.);
        closing.ending = true;
        let pose = pose(&closing);
        assert_eq!((pose.x, pose.y, pose.opacity), (392., 140., 0.));
    }

    #[test]
    fn only_the_newest_three_live_toasts_show() {
        assert_eq!(
            limited(&[false, true, false, false, false]),
            [false, false, false, false, true]
        );
    }

    #[test]
    fn thread_toasts_show_only_on_their_thread() {
        assert!(shows_on(None, None));
        assert!(shows_on(Some("t"), Some("t")));
        assert!(!shows_on(Some("t"), Some("u")));
        assert!(!shows_on(Some("t"), None));
    }

    #[test]
    fn long_errors_clamp_and_offer_copying() {
        let error = Toast::error("Action failed").description("x".repeat(180));
        assert!(error.clamps_description() && error.copy_text().is_some());
        assert!(!error.clone().hide_copy().has_trailing());
        assert!(
            !Toast::warning("w")
                .description("x".repeat(200))
                .clamps_description()
        );
        assert_eq!(Toast::loading("l").timer(), None);
        assert_eq!(Toast::info("i").sticky().timer(), None);
    }

    #[test]
    fn easing_matches_css_endpoints() {
        assert_eq!(cubic_bezier(0.22, 1., 0.36, 1., 0.), 0.);
        assert!((cubic_bezier(0.22, 1., 0.36, 1., 1.) - 1.).abs() < 1e-4);
        // The ease-out curve is well past halfway at a quarter of the time.
        assert!(cubic_bezier(0.22, 1., 0.36, 1., 0.25) > 0.7);
        assert!((cubic_bezier(0.25, 0.1, 0.25, 1., 0.5) - 0.8024).abs() < 1e-2);
    }
}
