//! Dictation in an editor (`useEnvironmentSpeechInput`, `useTextFieldSpeech`), its controls
//! (`ComposerSpeechButton.tsx`, `VoiceInputPill.tsx`, `VoiceInputErrorPill.tsx`), the indicator
//! for a recording whose editor is off screen (`GlobalVoiceInputIndicator.tsx`), the dictation
//! shortcut (`useDictationShortcut.ts`), and the composer's hooks into them.

use super::ComposerView;
use super::voice_setup::Setup;
use crate::environment::EnvId;
use crate::i18n::{t, t_ctx, t_with};
use crate::state::{Route, Stores};
use crate::ui::widgets::{Typography, lucide, tip};
use crate::voice::session::{
    CommitDraft, ReadDraft, RecordingContext, Resolved, StatusListener, Submit, Target,
};
use crate::voice::speech::{SpeechStatus, StatusState};
use crate::voice::state::{ErrorAction, ErrorCode, Phase, VoiceState};
use crate::voice::VoiceSession;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;
use std::time::{Duration, Instant};

actions!(t3_voice, [OpenVoiceSettings]);

const WAVEFORM_BARS: usize = 24;
const REST_SCALE: f32 = 0.2;
const HOLD_THRESHOLD: Duration = Duration::from_millis(300);

/// Default matches the composer's send button; compact the `xs` buttons beside text fields.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Default,
    Compact,
}

pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// The recent levels the waveform draws, newest last.
#[derive(Clone, Default)]
pub struct Levels {
    levels: [f32; WAVEFORM_BARS],
    last: f32,
}

impl Levels {
    pub fn push(&mut self, level: f32) {
        if level == self.last {
            return;
        }
        self.last = level;
        self.levels.copy_within(1.., 0);
        self.levels[WAVEFORM_BARS - 1] = level;
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn snapshot(&self) -> [f32; WAVEFORM_BARS] {
        self.levels
    }
}

/// `VoiceWaveform`: 24 bars that rise with the level.
pub fn waveform(levels: &[f32; WAVEFORM_BARS], cx: &App) -> Div {
    let foreground = cx.theme().foreground;
    h_flex()
        .h(px(16.))
        .min_w_0()
        .flex_1()
        .justify_end()
        .gap_0p5()
        .overflow_hidden()
        .children(levels.iter().map(|level| {
            let scale = level.max(REST_SCALE);
            div()
                .w(px(2.))
                .h(px(16. * scale))
                .flex_none()
                .rounded_full()
                .bg(foreground.opacity(0.3 + level * 0.55))
        }))
}

fn format_elapsed(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// `VoiceInputPill`: the capsule every dictation state renders in.
pub fn pill(size: Size, error: bool, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .min_w_0()
        .gap(px(6.))
        .border_1()
        .map(|d| match size {
            Size::Compact => d.h(px(24.)).rounded(px(6.)),
            Size::Default => d.h(px(32.)).flex_shrink(1.).rounded_full().p_0p5(),
        })
        .map(|d| {
            if error {
                d.bg(theme.danger.opacity(0.06))
                    .text_color(theme.danger)
                    .border_color(theme.danger.opacity(0.24))
            } else {
                d.bg(theme.muted.opacity(0.48)).border_color(theme.border)
            }
        })
}

/// `Button variant="ghost"` at `icon-sm-pill` or `icon-xs`.
fn ghost_icon(id: impl Into<ElementId>, icon: Lucide, size: Size, cx: &App) -> Stateful<Div> {
    let accent = cx.theme().accent;
    let color = crate::theme::extra(cx).icon_muted;
    div()
        .id(id.into())
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .map(|d| match size {
            Size::Default => d.size(px(28.)).rounded_full(),
            Size::Compact => d.size(px(24.)).rounded(px(6.)),
        })
        .hover(move |s| s.bg(accent))
        .child(lucide(icon).size(px(if size == Size::Compact { 14. } else { 16. })).text_color(color))
}

/// `Button size="sm-pill"` (or `xs`) in `ghost` or `outline`.
fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>, outline: bool, size: Size, enabled: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let hover = if theme.is_dark() {
        theme.background.blend(theme.input.opacity(0.64))
    } else {
        theme.popover.blend(accent.opacity(0.5))
    };
    div()
        .id(id.into())
        .flex_none()
        .flex()
        .items_center()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .map(|d| match size {
            Size::Default => d.h(px(28.)).px(px(10.)).rounded_full().tw_sm(),
            Size::Compact => d.h(px(24.)).px(px(7.)).rounded(px(6.)).tw_xs(),
        })
        .when(outline, |d| {
            d.border_1()
                .border_color(theme.input)
                .bg(crate::ui::dialog::control_fill(cx))
                .shadow(crate::ui::dialog::control_shadow())
        })
        .map(|d| {
            if enabled {
                d.cursor_pointer().hover(move |s| s.bg(if outline { hover } else { accent }))
            } else {
                d.opacity(0.64)
            }
        })
        .child(label.into())
}

fn spinner(size: f32, color: Hsla) -> AnyElement {
    lucide(Lucide::LoaderCircle)
        .size(px(size))
        .flex_none()
        .text_color(color)
        .with_animation(
            "voice-spinner",
            Animation::new(Duration::from_secs(1)).repeat(),
            |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}

fn with_shortcut(label: &str, shortcut: Option<&str>) -> String {
    match shortcut {
        Some(shortcut) => t_with("{label} ({shortcut})", &[("label", label), ("shortcut", shortcut)]),
        None => label.to_owned(),
    }
}

/// What a pill shows and does; every handler keeps editor focus where it is.
#[derive(Clone)]
pub struct PillProps {
    pub id: SharedString,
    pub state: VoiceState,
    pub levels: [f32; WAVEFORM_BARS],
    pub started_at: Option<Instant>,
    pub size: Size,
    pub finish_shortcut: Option<String>,
    pub cancel_shortcut: Option<String>,
    pub disabled: bool,
    pub on_start: Action,
    pub on_stop: Action,
    pub on_cancel: Action,
    pub on_skip: Action,
}

/// `VoiceInputErrorPill`.
fn error_pill(props: &PillProps, cx: &App) -> AnyElement {
    let state = &props.state;
    let message: SharedString = state.error.clone().unwrap_or_else(|| t("Voice input failed")).into();
    let label = state.error_code.map_or_else(|| t("Voice input failed"), ErrorCode::label);
    let settings = state.error_action == Some(ErrorAction::Settings);
    let action = if settings {
        t("Settings")
    } else if state.error_code == Some(ErrorCode::TranscriptionFailed) {
        t_ctx("Retry", "verb, retries transcription")
    } else {
        t("Record again")
    };
    let dismiss = props.on_cancel.clone();
    let retry = props.on_start.clone();
    let cancel = props.on_cancel.clone();
    let dismiss_tip = match &props.cancel_shortcut {
        Some(shortcut) => t_with("Dismiss ({shortcut})", &[("shortcut", shortcut)]),
        None => t("Dismiss"),
    };
    pill(props.size, true, cx)
        .child(
            ghost_icon(SharedString::from(format!("{}-dismiss", props.id)), Lucide::X, props.size, cx)
                .tooltip(tip(dismiss_tip))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, window, cx| dismiss(window, cx)),
        )
        .child(
            h_flex()
                .id(SharedString::from(format!("{}-status", props.id)))
                .min_w_0()
                .gap(px(6.))
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .tooltip(tip(message))
                .child(lucide(Lucide::CircleAlert).size(px(14.)).flex_none())
                .child(div().min_w_0().truncate().child(label)),
        )
        .map(|d| {
            if state.error_action.is_some() {
                let enabled = !props.disabled;
                d.child(
                    div().ml_auto().child(
                        text_button(SharedString::from(format!("{}-action", props.id)), action, true, props.size, enabled, cx)
                            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                            .when(enabled, |b| {
                                b.on_click(move |_, window, cx| {
                                    if settings {
                                        cancel(window, cx);
                                        crate::ui::settings::voice::open_at(None, window, cx);
                                    } else {
                                        retry(window, cx);
                                    }
                                })
                            }),
                    ),
                )
            } else {
                d.child(div().w(px(6.)).flex_none())
            }
        })
        .into_any_element()
}

/// `ComposerSpeechRecordingPill`: nothing while idle.
pub fn recording_pill(props: &PillProps, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme().clone();
    let phase = props.state.phase;
    if phase == Phase::Error {
        return Some(error_pill(props, cx));
    }
    if phase == Phase::Idle {
        return None;
    }
    let recording = phase == Phase::Recording;
    let starting = phase == Phase::Preparing;
    let layout = starting || recording;
    let trailing = layout || phase == Phase::PostProcessing;
    let cancel = props.on_cancel.clone();
    let cancel_tip = with_shortcut(&t("Cancel voice input"), props.cancel_shortcut.as_deref());
    let status = props.state.status().unwrap_or_default();
    let body = if layout {
        let elapsed = props
            .started_at
            .filter(|_| !starting)
            .map_or(0, |at| at.elapsed().as_secs());
        let levels = if starting { [0.; WAVEFORM_BARS] } else { props.levels };
        h_flex()
            .min_w_0()
            .flex_1()
            .gap_2()
            .overflow_hidden()
            .child(
                div()
                    .size(px(8.))
                    .flex_none()
                    .rounded_full()
                    .bg(if starting { theme.muted_foreground.opacity(0.4) } else { theme.danger }),
            )
            .child(
                div()
                    .flex_none()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(format_elapsed(elapsed)),
            )
            .child(
                h_flex()
                    .mr(px(6.))
                    .w(px(64.))
                    .min_w_0()
                    .flex_grow(1.)
                    .flex_shrink(1.)
                    .child(waveform(&levels, cx)),
            )
    } else {
        h_flex()
            .min_w_0()
            .flex_1()
            .gap_2()
            .overflow_hidden()
            .when(!trailing, |d| d.pr(px(10.)))
            .child(spinner(14., theme.muted_foreground))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(status),
            )
    };
    let trailing_control = if phase == Phase::PostProcessing {
        let skip = props.on_skip.clone();
        Some(
            text_button(
                SharedString::from(format!("{}-skip", props.id)),
                t_ctx("Skip", "verb, skips cleaning up the transcript"),
                false,
                props.size,
                true,
                cx,
            )
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, window, cx| skip(window, cx))
                .into_any_element(),
        )
    } else if layout {
        let stop = props.on_stop.clone();
        let finish_tip = with_shortcut(&t("Finish voice input"), props.finish_shortcut.as_deref());
        let hover = theme.primary.opacity(0.9);
        Some(
            div()
                .id(SharedString::from(format!("{}-finish", props.id)))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.primary)
                .map(|d| match props.size {
                    Size::Default => d.size(px(28.)).rounded_full(),
                    Size::Compact => d.size(px(24.)).rounded(px(6.)),
                })
                .when(starting, |d| d.opacity(0.64))
                .when(!starting, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                .tooltip(tip(finish_tip))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .when(!starting, |d| d.on_click(move |_, window, cx| stop(window, cx)))
                .child(if starting {
                    spinner(16., theme.primary_foreground)
                } else {
                    lucide(Lucide::Check)
                        .size(px(16.))
                        .text_color(theme.primary_foreground)
                        .into_any_element()
                })
                .into_any_element(),
        )
    } else {
        None
    };
    Some(
        pill(props.size, false, cx)
            .child(
                ghost_icon(SharedString::from(format!("{}-cancel", props.id)), Lucide::X, props.size, cx)
                    .tooltip(tip(cancel_tip))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(move |_, window, cx| cancel(window, cx)),
            )
            .child(body)
            .children(trailing_control)
            .into_any_element(),
    )
}

/// `ComposerSpeechButton`: the microphone while idle.
pub fn mic_button(id: impl Into<ElementId>, size: Size, shortcut: Option<&str>, disabled: bool, on_start: Action, cx: &App) -> AnyElement {
    let label = with_shortcut(&t("Start voice input"), shortcut);
    let accent = cx.theme().accent;
    let color = cx.theme().muted_foreground;
    let side = if size == Size::Compact { 24. } else { 28. };
    div()
        .id(id.into())
        .size(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if size == Size::Compact { 6. } else { 8. }))
        .tooltip(tip(label))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .map(|d| {
            if disabled {
                d.opacity(0.64)
            } else {
                d.cursor_pointer()
                    .hover(move |s| s.bg(accent))
                    .on_click(move |_, window, cx| on_start(window, cx))
            }
        })
        .child(lucide(Lucide::Mic).size(px(if size == Size::Compact { 14. } else { 16. })).text_color(color))
        .into_any_element()
}

/// The live words in a muted box above the editor's footer.
pub fn preview_box(committed: &str, tentative: &str, compact: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let text = StyledText::new(format!("{committed}{tentative}")).with_highlights([(
        committed.len()..committed.len() + tentative.len(),
        HighlightStyle {
            color: Some(theme.muted_foreground),
            ..Default::default()
        },
    )]);
    let base = gpui_kit::component::v_flex()
        .overflow_hidden()
        .justify_end()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .bg(theme.muted.opacity(0.3))
        .tw_sm()
        .text_color(theme.foreground);
    if compact {
        base.w_full().max_h(px(96.)).px(px(10.)).py(px(6.)).child(text)
    } else {
        base.mx_4().mb_3().max_h(px(128.)).px_3().py_2().line_height(relative(1.625)).child(text)
    }
}

/// Where the shortcut reaches this editor: always (the composer), only while it has focus (a
/// text field), or not at all (the model test).
#[derive(Clone)]
pub enum Shortcut {
    Untargeted,
    Focus(FocusHandle),
    None,
}

pub type ReadStored = Rc<dyn Fn(&str, &App) -> Option<String>>;
pub type CommitStored = Rc<dyn Fn(&str, String, &mut App)>;
pub type OpenStored = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// A stored draft the recording can still land in once its editor shows another.
#[derive(Clone)]
pub struct Persistent {
    pub read: ReadStored,
    pub commit: CommitStored,
    pub open: OpenStored,
}

/// How the field reads and writes its editor.
#[derive(Clone)]
pub struct Binding {
    pub read: ReadDraft,
    pub commit: CommitDraft,
    pub persistent: Option<Persistent>,
}

/// What the editor shows now; the field follows it every render.
#[derive(Clone, PartialEq)]
pub struct Sync {
    pub owner: String,
    pub label: Option<String>,
    pub environment: EnvId,
    pub project: Option<(String, String)>,
    pub disabled: bool,
    pub presented: bool,
}

/// One editor's dictation (`useEnvironmentSpeechInput`).
pub struct VoiceField {
    pub(super) session: Entity<VoiceSession>,
    stores: Stores,
    binding: Binding,
    pub size: Size,
    offer_setup: bool,
    cleanup: bool,
    pub(super) sync: Sync,
    /// What the editor shows, for the recording's draft readers: they run while this field may
    /// be mid-update, so they read this instead of the entity.
    shown: Rc<std::cell::RefCell<(Sync, RecordingContext)>>,
    pub shortcut: Shortcut,
    pub(super) setup: Setup,
    pub(super) setup_focus: FocusHandle,
    /// The destination's status as this editor last probed it.
    pub(super) status: Option<(EnvId, Option<SpeechStatus>)>,
    probing: Option<(EnvId, Task<()>)>,
    pub(super) start_request: u64,
    levels: Levels,
    activity: Option<Subscription>,
    tick: Option<Task<()>>,
    pressed: Option<Press>,
    _subscriptions: Vec<Subscription>,
}

/// A held dictation chord (`pressed` in `useDictationShortcut`).
#[derive(Clone)]
struct Press {
    keystroke: Keystroke,
    started_at: Instant,
    mode: String,
}

/// Every field the shortcut can reach.
#[derive(Default)]
struct Fields(Vec<WeakEntity<VoiceField>>);

impl Global for Fields {}

impl VoiceField {
    pub fn new(binding: Binding, size: Size, offer_setup: bool, cleanup: bool, shortcut: Shortcut, sync: Sync, cx: &mut Context<Self>) -> Self {
        let session = VoiceSession::global(cx);
        let stores = Stores::get(cx);
        let subscriptions = vec![
            cx.observe(&session, |this, _, cx| this.follow_session(cx)),
            cx.observe(&stores.prefs, |_, _, cx| cx.notify()),
        ];
        let weak = cx.entity().downgrade();
        cx.default_global::<Fields>().0.push(weak);
        let id = cx.entity_id();
        cx.on_release(move |this, cx| {
            let owner = this.sync.owner.clone();
            let session = this.session.clone();
            cx.defer(move |cx| {
                session.update(cx, |session, cx| {
                    session.present(id, None, cx);
                    session.owner_changed(&owner, cx);
                });
            });
        })
        .detach();
        let context = RecordingContext {
            environment: sync.environment.clone(),
            project_id: sync.project.as_ref().map(|(id, _)| id.clone()),
            project_name: sync.project.as_ref().map(|(_, name)| name.clone()),
            cleanup,
        };
        let mut this = Self {
            session,
            stores,
            binding,
            size,
            offer_setup,
            cleanup,
            shown: Rc::new(std::cell::RefCell::new((sync.clone(), context))),
            sync,
            shortcut,
            setup: Setup::default(),
            setup_focus: cx.focus_handle(),
            status: None,
            probing: None,
            start_request: 0,
            levels: Levels::default(),
            activity: None,
            tick: None,
            pressed: None,
            _subscriptions: subscriptions,
        };
        this.follow_session(cx);
        this.present(cx);
        this
    }

    /// Follows the editor: another owner leaves a recording that cannot outlive it behind.
    pub fn sync(&mut self, sync: Sync, cx: &mut Context<Self>) {
        if sync == self.sync {
            return;
        }
        let previous = std::mem::replace(&mut self.sync, sync);
        *self.shown.borrow_mut() = (self.sync.clone(), self.context());
        let presence_changed =
            previous.presented != self.sync.presented || previous.owner != self.sync.owner;
        if previous.owner != self.sync.owner || (self.sync.disabled && !previous.disabled) {
            self.start_request += 1;
            self.setup = Setup::default();
            let session = self.session.clone();
            let owner_changed = previous.owner != self.sync.owner;
            let owner = if owner_changed { previous.owner } else { self.sync.owner.clone() };
            cx.defer(move |cx| {
                session.update(cx, |session, cx| {
                    if owner_changed {
                        session.owner_changed(&owner, cx);
                    } else if session.owner_key() == Some(owner.as_str()) {
                        session.cancel(cx);
                    }
                })
            });
        }
        if presence_changed {
            self.present(cx);
        }
        cx.notify();
    }

    fn present(&self, cx: &mut Context<Self>) {
        let owner = self.sync.presented.then(|| self.sync.owner.clone());
        let session = self.session.clone();
        let id = cx.entity_id();
        cx.defer(move |cx| session.update(cx, |session, cx| session.present(id, owner, cx)));
    }

    fn follow_session(&mut self, cx: &mut Context<Self>) {
        let owns = self.owns(cx);
        if owns && self.activity.is_none() {
            let activity = self.session.read(cx).activity.clone();
            self.activity = Some(cx.observe(&activity, |this, activity, cx| {
                this.levels.push(activity.read(cx).level);
                cx.notify();
            }));
        } else if !owns {
            self.activity = None;
            self.levels.reset();
        }
        let recording = owns && self.session.read(cx).state().phase == Phase::Recording;
        if recording && self.tick.is_none() {
            // The elapsed time moves once a second, and only while this editor records.
            self.tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        } else if !recording {
            self.tick = None;
        }
        self.probe(cx);
        cx.notify();
    }

    pub fn owns(&self, cx: &App) -> bool {
        self.session.read(cx).owner_key() == Some(self.sync.owner.as_str())
    }

    /// `state`: idle unless this editor's draft holds the recording.
    pub fn state(&self, cx: &App) -> VoiceState {
        if self.owns(cx) {
            self.session.read(cx).state().clone()
        } else {
            VoiceState::IDLE
        }
    }

    pub fn blocks_submission(&self, cx: &App) -> bool {
        self.state(cx).blocks_submission()
    }

    pub fn preparing(&self, cx: &App) -> bool {
        self.state(cx).phase == Phase::Preparing
    }

    /// The live words while recording or transcribing this draft.
    pub fn preview(&self, cx: &App) -> Option<crate::voice::stream::Preview> {
        let state = self.state(cx);
        if !matches!(state.phase, Phase::Recording | Phase::Transcribing) {
            return None;
        }
        self.session.read(cx).activity.read(cx).preview.clone()
    }

    /// `probeSpeechStatus` once the chosen environment is connected.
    fn probe(&mut self, cx: &mut Context<Self>) {
        let destination = self.session.read(cx).destination().clone();
        let Some(granted) = destination.granted().filter(|g| g.ready && g.cloud.is_none()) else {
            self.probing = None;
            return;
        };
        if self.status.as_ref().is_some_and(|(env, _)| *env == granted.env)
            || self.probing.as_ref().is_some_and(|(env, _)| *env == granted.env)
        {
            return;
        }
        let env = granted.env.clone();
        let probe = self.session.update(cx, |session, cx| session.probe_status(&env, false, cx));
        let probed = env.clone();
        self.probing = Some((
            env,
            cx.spawn(async move |this, cx| {
                let status = probe.await.ok();
                let _ = this.update(cx, |this, cx| {
                    this.status = Some((probed, status));
                    this.probing = None;
                    cx.notify();
                });
            }),
        ));
    }

    /// Why the destination cannot dictate, once its status says so.
    pub fn status_reason(&self, cx: &App) -> Option<String> {
        match self.current_status(cx) {
            Some(SpeechStatus::Unsupported { reason }) => Some(reason),
            _ => None,
        }
    }

    pub(super) fn current_status(&self, cx: &App) -> Option<SpeechStatus> {
        let granted = self.session.read(cx).destination().granted()?.clone();
        if granted.cloud.is_some() {
            return None;
        }
        match &self.status {
            Some((env, status)) if *env == granted.env => status.clone(),
            _ => None,
        }
    }

    /// `available`: a destination that can take audio, and no other draft holding it.
    pub fn available(&self, cx: &App) -> bool {
        let session = self.session.read(cx);
        let busy_elsewhere = !self.owns(cx) && session.state().blocks_submission();
        let ready = match session.destination() {
            Resolved::Unset => self.offer_setup,
            Resolved::Off => false,
            Resolved::Granted(granted) => {
                granted.ready
                    && (granted.cloud.is_some()
                        || matches!(&self.status, Some((env, status)) if *env == granted.env
                            && !matches!(status, Some(SpeechStatus::Unsupported { .. }))))
            }
        };
        ready && !busy_elsewhere
    }

    /// `createTarget`: while this editor shows the owner the live editor is the draft,
    /// otherwise the stored one.
    fn target(&self, window: &Window, cx: &mut Context<Self>) -> Target {
        let owner = self.sync.owner.clone();
        let field = cx.entity().downgrade();
        let shown = self.shown.clone();
        let live = {
            let (field, owner, shown) = (field.clone(), owner.clone(), shown.clone());
            move |_: &App| field.upgrade().is_some() && shown.borrow().0.owner == owner
        };
        let start_context = self.context();
        let persistent = self.binding.persistent.clone();
        let read: ReadDraft = {
            let (live, read, persistent, owner) =
                (live.clone(), self.binding.read.clone(), persistent.clone(), owner.clone());
            Rc::new(move |cx| {
                if live(cx) {
                    return read(cx);
                }
                let text = (persistent.as_ref()?.read)(&owner, cx)?;
                let end = text.len();
                Some((text, (end, end)))
            })
        };
        let commit: CommitDraft = {
            let (live, commit, persistent, owner, shown) =
                (live.clone(), self.binding.commit.clone(), persistent.clone(), owner.clone(), shown.clone());
            Rc::new(move |text, cursor, window, cx| {
                if !live(cx) {
                    if let Some(persistent) = &persistent {
                        (persistent.commit)(&owner, text, cx);
                    }
                    return;
                }
                if shown.borrow().0.disabled {
                    return;
                }
                commit(text, cursor, window, cx);
            })
        };
        let context = Rc::new(move |cx: &App| {
            if live(cx) {
                return shown.borrow().1.clone();
            }
            start_context.clone()
        });
        Target {
            owner_key: owner.clone(),
            label: self.sync.label.clone(),
            persistent: persistent.is_some(),
            open: persistent.map(|p| {
                let open = p.open.clone();
                Rc::new(move |window: &mut Window, cx: &mut App| open(&owner, window, cx)) as Action
            }),
            read,
            commit,
            context,
            window: Some(window.window_handle()),
        }
    }

    fn context(&self) -> RecordingContext {
        RecordingContext {
            environment: self.sync.environment.clone(),
            project_id: self.sync.project.as_ref().map(|(id, _)| id.clone()),
            project_name: self.sync.project.as_ref().map(|(_, name)| name.clone()),
            cleanup: self.cleanup,
        }
    }

    /// `start`.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sync.disabled || (self.setup.open && self.setup.downloading) {
            return;
        }
        let destination = self.session.read(cx).destination().clone();
        let granted = match destination {
            Resolved::Unset => {
                if self.offer_setup {
                    crate::ui::settings::voice::open_at(Some("voice-transcription-destination"), window, cx);
                }
                return;
            }
            Resolved::Off => return,
            Resolved::Granted(granted) => granted,
        };
        if self.session.read(cx).state().blocks_submission() || !granted.ready {
            return;
        }
        self.start_request += 1;
        let request = self.start_request;
        let target = self.target(window, cx);
        if granted.cloud.is_some() {
            self.session.update(cx, |session, cx| session.start(target, None, cx));
            return;
        }
        self.setup = Setup::default();
        let field = cx.entity().downgrade();
        let env = granted.env.clone();
        let on_status: StatusListener = {
            let field = field.clone();
            let env = env.clone();
            Rc::new(move |status, cx| {
                let _ = field.update(cx, |this, cx| this.handle_status(request, &env, status, cx));
            })
        };
        let missing = matches!(self.current_status(cx), Some(SpeechStatus::Supported(s)) if s.state == StatusState::MissingModel);
        if !missing {
            self.session.update(cx, |session, cx| session.start(target, Some(on_status), cx));
            return;
        }
        // Setup must stay usable without opening the microphone.
        let probe = self.session.update(cx, |session, cx| session.probe_status(&env, true, cx));
        cx.spawn_in(window, async move |this, cx| {
            let status = probe.await;
            let _ = this.update(cx, |this, cx| {
                if this.start_request != request {
                    return;
                }
                let status = match status {
                    Ok(status) => status,
                    Err(error) => {
                        this.stores.show_toast(
                            crate::state::Toast::error(t("Could not start voice input")).description(error),
                            cx,
                        );
                        return;
                    }
                };
                let blocked = match &status {
                    SpeechStatus::Unsupported { .. } => true,
                    SpeechStatus::Supported(s) => s.state == StatusState::MissingModel,
                };
                this.handle_status(request, &env, status, cx);
                if blocked || this.start_request != request {
                    return;
                }
                let on_status = on_status.clone();
                this.session.update(cx, |session, cx| session.start(target, Some(on_status), cx));
            });
        })
        .detach();
    }

    /// `handleStatus`: an environment that cannot transcribe says so; one without a model
    /// opens setup.
    fn handle_status(&mut self, request: u64, env: &EnvId, status: SpeechStatus, cx: &mut Context<Self>) {
        let still_current = request == self.start_request && !self.sync.disabled;
        if !still_current {
            return;
        }
        self.status = Some((env.clone(), Some(status.clone())));
        match &status {
            SpeechStatus::Unsupported { reason } => {
                self.session.update(cx, |session, cx| session.cancel(cx));
                self.stores.show_toast(
                    crate::state::Toast::error(t("Voice input is not available")).description(reason.clone()),
                    cx,
                );
            }
            SpeechStatus::Supported(supported) if supported.state == StatusState::MissingModel => {
                self.session.update(cx, |session, cx| session.cancel(cx));
                let (model_id, tier) = (supported.model_id.clone(), supported.benchmark_tier);
                self.load_setup_catalog(env.clone(), model_id, tier, request, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.owns(cx) {
            self.session.update(cx, |session, _| session.stop());
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.start_request += 1;
        self.setup = Setup::default();
        if self.owns(cx) {
            self.session.update(cx, |session, cx| session.cancel(cx));
        }
        cx.notify();
    }

    pub fn skip(&mut self, cx: &mut Context<Self>) {
        if self.owns(cx) {
            self.session.update(cx, |session, _| session.skip_post_processing());
        }
    }

    /// `submitAfterDictation`: sends now, or once the running dictation commits.
    pub fn submit_after_dictation(&mut self, submit: Submit, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state(cx);
        if self.sync.disabled || state.phase == Phase::Preparing {
            return;
        }
        if !state.blocks_submission() {
            let text = (self.binding.read)(cx).map(|(text, _)| text).unwrap_or_default();
            submit(text, window, cx);
            return;
        }
        let owner = self.sync.owner.clone();
        let handle = Some(window.window_handle());
        self.session
            .update(cx, |session, _| session.queue_submission(&owner, submit, handle));
    }

    /// `shortcutLabelForCommand("composer.dictation")`.
    pub fn shortcut_label(cx: &App) -> Option<String> {
        crate::ui::keys::label_in(
            "composer.dictation",
            crate::ui::keys::context().set("terminalFocus", false),
            cx,
        )
    }

    /// What this field's pill shows and does.
    pub fn pill_props(&self, cx: &mut Context<Self>) -> PillProps {
        let field = cx.entity().downgrade();
        let action = |f: fn(&mut VoiceField, &mut Window, &mut Context<VoiceField>)| -> Action {
            let field = field.clone();
            Rc::new(move |window, cx| {
                let _ = field.update(cx, |this, cx| f(this, window, cx));
            })
        };
        let cancel_shortcut = match self.shortcut {
            Shortcut::None => None,
            _ => Some("Esc".to_owned()),
        };
        PillProps {
            id: SharedString::from(format!("voice-{}", cx.entity_id())),
            state: self.state(cx),
            levels: self.levels.levels,
            started_at: self.session.read(cx).recording_started_at(),
            size: self.size,
            finish_shortcut: match self.shortcut {
                Shortcut::None => None,
                _ => Self::shortcut_label(cx),
            },
            cancel_shortcut,
            disabled: self.sync.disabled,
            on_start: action(|this, window, cx| this.start(window, cx)),
            on_stop: action(|this, _, cx| this.stop(cx)),
            on_cancel: action(|this, _, cx| this.cancel(cx)),
            on_skip: action(|this, _, cx| this.skip(cx)),
        }
    }

    fn press(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state(cx);
        let can_start = state.can_start();
        if can_start && (!self.available(cx) || self.sync.disabled) {
            return;
        }
        // A held chord repeats its keydown: the press already in hand covers it.
        if self.pressed.as_ref().is_some_and(|p| p.keystroke == *keystroke) {
            return;
        }
        if !can_start && state.phase != Phase::Recording {
            return;
        }
        self.pressed = None;
        if state.phase == Phase::Recording {
            self.stop(cx);
            return;
        }
        let mode = crate::voice::client(&self.stores, "voiceShortcutMode", cx)
            .as_str()
            .unwrap_or("auto")
            .to_owned();
        self.pressed = Some(Press {
            keystroke: keystroke.clone(),
            started_at: Instant::now(),
            mode,
        });
        self.start(window, cx);
    }

    /// Releasing the chord's key or one of its modifiers ends a hold.
    fn release(&mut self, key: Option<&str>, modifiers: Option<&Modifiers>, cx: &mut Context<Self>) {
        let Some(press) = self.pressed.clone() else { return };
        let ends = match (key, modifiers) {
            (Some(key), _) => key == press.keystroke.key,
            (None, Some(modifiers)) => {
                let held = &press.keystroke.modifiers;
                (held.control && !modifiers.control)
                    || (held.alt && !modifiers.alt)
                    || (held.shift && !modifiers.shift)
                    || (held.platform && !modifiers.platform)
            }
            (None, None) => true,
        };
        if !ends {
            return;
        }
        self.pressed = None;
        if should_finish_on_release(&press.mode, press.started_at.elapsed()) {
            let state = self.state(cx).phase;
            if state == Phase::Recording {
                self.stop(cx);
            } else if state == Phase::Preparing {
                // `press.starting.then(stop)`: the hold ended while the microphone opened.
                self.session.update(cx, |session, _| session.stop_once_recording());
            }
        }
    }
}

/// `shouldFinishDictationOnRelease`.
pub fn should_finish_on_release(mode: &str, held: Duration) -> bool {
    mode == "hold" || (mode == "auto" && held >= HOLD_THRESHOLD)
}

impl Render for VoiceField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let props = self.pill_props(cx);
        let setup = self.render_setup(window, cx);
        let available = self.available(cx);
        let control = recording_pill(&props, cx).or_else(|| {
            (available && props.state.phase == Phase::Idle).then(|| {
                mic_button(
                    SharedString::from(format!("{}-mic", props.id)),
                    self.size,
                    props.finish_shortcut.as_deref(),
                    props.disabled,
                    props.on_start.clone(),
                    cx,
                )
            })
        });
        h_flex()
            .min_w_0()
            .when(self.size == Size::Default, |d| d.flex_shrink(1.))
            .children(control)
            .children(setup)
    }
}

/// The busy field, then the focused one, then the untargeted one takes the shortcut.
fn shortcut_owner(window: &Window, cx: &App) -> Option<Entity<VoiceField>> {
    let fields: Vec<Entity<VoiceField>> = cx
        .try_global::<Fields>()?
        .0
        .iter()
        .filter_map(WeakEntity::upgrade)
        .filter(|f| !matches!(f.read(cx).shortcut, Shortcut::None))
        .collect();
    if let Some(busy) = fields.iter().find(|f| {
        let phase = f.read(cx).state(cx).phase;
        phase != Phase::Idle && phase != Phase::Error
    }) {
        return Some(busy.clone());
    }
    if let Some(focused) = fields.iter().find(|f| match &f.read(cx).shortcut {
        Shortcut::Focus(focus) => focus.contains_focused(window, cx),
        _ => false,
    }) {
        return Some(focused.clone());
    }
    fields
        .into_iter()
        .find(|f| matches!(f.read(cx).shortcut, Shortcut::Untargeted))
}

fn prune(cx: &mut App) {
    if cx.has_global::<Fields>() {
        cx.global_mut::<Fields>().0.retain(|f| f.upgrade().is_some());
    }
}

/// The chord that ran `composer.dictation`: the binding with the modifiers held now.
fn dictation_keystroke(window: &Window) -> Option<Keystroke> {
    let modifiers = window.modifiers();
    let strokes: Vec<Keystroke> = window
        .bindings_for_action(&crate::ui::keys::Dictation)
        .iter()
        .filter_map(|binding| binding.keystrokes().last().map(|k| k.inner().clone()))
        .collect();
    strokes
        .iter()
        .find(|k| k.modifiers == modifiers)
        .or(strokes.first())
        .cloned()
}

/// The dictation shortcut and Escape, wherever focus is (the window's key listeners).
pub fn shortcut_handlers(root: Div, cx: &mut Context<crate::ui::Workspace>) -> Div {
    root.on_action(cx.listener(|this, _: &crate::ui::keys::Dictation, window, cx| {
        prune(cx);
        if this.palette_open {
            return;
        }
        let Some(field) = shortcut_owner(window, cx) else {
            cx.propagate();
            return;
        };
        let Some(keystroke) = dictation_keystroke(window) else { return };
        field.update(cx, |field, cx| field.press(&keystroke, window, cx));
    }))
    .capture_key_up(|event: &KeyUpEvent, window, cx| {
        release_all(Some(&event.keystroke.key), None, window, cx);
    })
    .on_modifiers_changed(|event: &ModifiersChangedEvent, window, cx| {
        release_all(None, Some(&event.modifiers), window, cx);
    })
    .capture_action(|_: &gpui_kit::component::input::Escape, window, cx| {
        if escape(window, cx) {
            cx.stop_propagation();
        }
    })
    .capture_key_down(|event: &KeyDownEvent, window, cx| {
        if event.keystroke.key == "escape" && escape(window, cx) {
            cx.stop_propagation();
        }
    })
    .on_action(cx.listener(|this, _: &OpenVoiceSettings, window, cx| {
        this.open_settings(crate::ui::settings::Pane::Voice, window, cx)
    }))
}

fn release_all(key: Option<&str>, modifiers: Option<&Modifiers>, _window: &mut Window, cx: &mut App) {
    let fields: Vec<Entity<VoiceField>> = cx
        .try_global::<Fields>()
        .map(|f| f.0.iter().filter_map(WeakEntity::upgrade).collect())
        .unwrap_or_default();
    for field in fields {
        field.update(cx, |field, cx| field.release(key, modifiers, cx));
    }
}

/// Escape cancels a running dictation, unless it belongs to another editor or dialog.
fn escape(window: &mut Window, cx: &mut App) -> bool {
    let Some(field) = shortcut_owner(window, cx) else { return false };
    let (busy, pressed, focus) = {
        let f = field.read(cx);
        let phase = f.state(cx).phase;
        (phase != Phase::Idle && phase != Phase::Error, f.pressed.is_some(), f.shortcut.clone())
    };
    if !busy && !pressed {
        return false;
    }
    let ours = match &focus {
        Shortcut::Focus(handle) => handle.contains_focused(window, cx),
        _ => false,
    };
    // Escape inside another dialog closes it before dictation cancels.
    let other_dialog = !ours && Stores::get(cx).nav.read(cx).route.is_modal();
    if other_dialog {
        return false;
    }
    field.update(cx, |field, cx| {
        field.pressed = None;
        field.cancel(cx);
    });
    true
}

/// `GlobalVoiceInputIndicator`: the recording of a draft that is off screen, at the window's top.
pub struct Indicator {
    session: Entity<VoiceSession>,
    levels: Levels,
    activity: Option<Subscription>,
    tick: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct IndicatorSlot(Entity<Indicator>);

impl Global for IndicatorSlot {}

/// The views the window draws above everything for voice input.
pub fn views(cx: &mut App) -> Vec<AnyView> {
    if !cx.has_global::<Stores>() {
        return Vec::new();
    }
    if let Some(slot) = cx.try_global::<IndicatorSlot>() {
        return vec![slot.0.clone().into()];
    }
    let session = VoiceSession::global(cx);
    let indicator = cx.new(|cx| Indicator {
        _subscriptions: vec![cx.observe(&session, |this: &mut Indicator, _, cx| this.follow(cx))],
        session,
        levels: Levels::default(),
        activity: None,
        tick: None,
    });
    cx.set_global(IndicatorSlot(indicator.clone()));
    vec![indicator.into()]
}

impl Indicator {
    fn shown(&self, cx: &App) -> bool {
        let session = self.session.read(cx);
        session.state().phase != Phase::Idle
            && session.target().is_some_and(|t| !session.presented(&t.owner_key))
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        if shown && self.activity.is_none() {
            let activity = self.session.read(cx).activity.clone();
            self.activity = Some(cx.observe(&activity, |this, activity, cx| {
                this.levels.push(activity.read(cx).level);
                cx.notify();
            }));
        } else if !shown {
            self.activity = None;
            self.levels.reset();
        }
        let recording = shown && self.session.read(cx).state().phase == Phase::Recording;
        if recording && self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        } else if !recording {
            self.tick = None;
        }
        cx.notify();
    }
}

impl Render for Indicator {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown(cx) {
            return div().into_any_element();
        }
        let session = self.session.read(cx);
        let Some(target) = session.target().cloned() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let state = session.state().clone();
        let started_at = session.recording_started_at();
        let weak = self.session.downgrade();
        let act = |f: fn(&mut VoiceSession, &mut Context<VoiceSession>)| -> Action {
            let weak = weak.clone();
            Rc::new(move |_, cx| {
                let _ = weak.update(cx, f);
            })
        };
        let restart = {
            let (weak, target) = (weak.clone(), target.clone());
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |s, cx| s.start(target.clone(), None, cx));
            }) as Action
        };
        let props = PillProps {
            id: "voice-indicator".into(),
            state,
            levels: self.levels.levels,
            started_at,
            size: Size::Default,
            finish_shortcut: None,
            cancel_shortcut: None,
            disabled: false,
            on_start: restart,
            on_stop: act(|s, _| s.stop()),
            on_cancel: act(|s, cx| s.cancel(cx)),
            on_skip: act(|s, _| s.skip_post_processing()),
        };
        let open = target.open.clone();
        let accent = theme.accent;
        let label: SharedString = target.label.clone().unwrap_or_else(|| t("Untitled thread")).into();
        let name = div()
            .id("voice-indicator-open")
            .h(px(28.))
            .px(px(10.))
            .min_w_0()
            .flex_shrink(1.)
            .flex()
            .items_center()
            .rounded_full()
            .tw_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground)
            .map(|d| match open {
                Some(open) => d
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent))
                    .on_click(move |_, window, cx| open(window, cx)),
                None => d.opacity(0.64),
            })
            .child(div().min_w_0().truncate().child(label));
        div()
            .absolute()
            .top_3()
            .left_0()
            .right_0()
            .px_4()
            .flex()
            .justify_center()
            .child(
                h_flex()
                    .id("voice-indicator")
                    .occlude()
                    .max_w_full()
                    .gap_1()
                    .p_0p5()
                    .rounded_full()
                    .bg(theme.popover)
                    .shadow_lg()
                    .child(name)
                    .children(recording_pill(&props, cx)),
            )
            .into_any_element()
    }
}

/// `useTextFieldSpeech`: dictation into a plain text box; the shortcut reaches it while it has
/// focus.
pub fn text_field(textarea: &Entity<gpui_kit::component::input::TextareaState>, sync: Sync, cx: &mut App) -> Entity<VoiceField> {
    let read: ReadDraft = {
        let textarea = textarea.downgrade();
        Rc::new(move |cx| {
            let state = textarea.upgrade()?;
            let state = state.read(cx);
            let range = state.selected_range();
            Some((state.value().to_string(), (range.start, range.end)))
        })
    };
    let commit: CommitDraft = {
        let textarea = textarea.downgrade();
        Rc::new(move |text, cursor, window, cx| {
            if let Some(textarea) = textarea.upgrade() {
                textarea.update(cx, |state, cx| {
                    state.set_value(text, window, cx);
                    state.set_selected_range(cursor..cursor, cx);
                    state.focus(window, cx);
                });
            }
        })
    };
    let focus = textarea.read(cx).focus_handle(cx);
    cx.new(|cx| {
        VoiceField::new(
            Binding {
                read,
                commit,
                persistent: None,
            },
            Size::Compact,
            false,
            true,
            Shortcut::Focus(focus),
            sync,
            cx,
        )
    })
}

/// `TextFieldSpeechControls`' live words, which sit above the field's buttons.
pub fn text_field_preview(field: &Entity<VoiceField>, cx: &App) -> Option<AnyElement> {
    let preview = field.read(cx).preview(cx)?;
    Some(preview_box(&preview.committed, &preview.tentative, true, cx).mb_2().into_any_element())
}

impl ComposerView {
    /// The composer's draft for dictation: the routed draft while shown, the stored one after.
    pub(super) fn voice_field(this: WeakEntity<ComposerView>, fixed: bool, cx: &mut Context<ComposerView>) -> Entity<VoiceField> {
        let read: ReadDraft = {
            let this = this.clone();
            Rc::new(move |cx| {
                let composer = this.upgrade()?;
                let input = composer.read(cx).input.read(cx);
                Some((input.value().to_string(), {
                    let range = input.selected_range();
                    (range.start, range.end)
                }))
            })
        };
        let commit: CommitDraft = {
            let this = this.clone();
            Rc::new(move |text, cursor, window, cx| {
                let _ = this.update(cx, |composer, cx| {
                    composer.set_prompt(text, window, cx);
                    composer.input.update(cx, |state, cx| {
                        state.set_selected_range(cursor..cursor, cx);
                        state.focus(window, cx);
                    });
                    cx.notify();
                });
            })
        };
        let persistent = Persistent {
            read: {
                let this = this.clone();
                Rc::new(move |owner, cx| {
                    let composer = this.upgrade()?;
                    let composer = composer.read(cx);
                    composer.drafts.get(owner).cloned().or_else(|| (composer.route_key == owner).then(|| composer.input.read(cx).value().to_string()))
                })
            },
            commit: {
                let this = this.clone();
                Rc::new(move |owner, text, cx| {
                    let _ = this.update(cx, |composer, _| {
                        composer.drafts.insert(owner.to_owned(), text);
                    });
                })
            },
            open: Rc::new(|owner, _, cx| {
                let stores = Stores::get(cx);
                let route = match owner.split_once(':') {
                    Some(("thread", id)) => Route::Thread(id.to_owned()),
                    Some(("draft", project)) => Route::Draft {
                        project_id: (!project.is_empty()).then(|| project.to_owned()),
                    },
                    _ => return,
                };
                stores.navigate(route, cx);
            }),
        };
        let shortcut = if fixed {
            Shortcut::None
        } else {
            Shortcut::Untargeted
        };
        let sync = Sync {
            owner: String::new(),
            label: None,
            environment: EnvId::primary(),
            project: None,
            disabled: true,
            presented: true,
        };
        cx.new(|cx| {
            VoiceField::new(
                Binding {
                    read,
                    commit,
                    persistent: Some(persistent),
                },
                Size::Default,
                true,
                true,
                shortcut,
                sync,
                cx,
            )
        })
    }

    /// What the voice field follows: the question or the thread draft, and the editor's lock.
    pub(super) fn sync_voice(&mut self, disabled: bool, cx: &mut Context<Self>) {
        let route = self.route(cx);
        let question = self.has_question(cx);
        let owner = match (&route, question) {
            (Route::Thread(id), true) => format!("question:{id}"),
            _ => self.route_key.clone(),
        };
        let shell = &self.stores.shell.read(cx).shell;
        let (environment, project, label) = match &route {
            Route::Thread(id) => {
                let thread = shell.thread(id);
                let project = thread.and_then(|t| shell.project(&t.project_id)).map(|p| (p.id.clone(), p.title.clone()));
                (self.stores.thread_env(id, cx), project, thread.map(|t| t.title.clone()))
            }
            _ => {
                let project = self.draft_project(cx).and_then(|id| shell.project(&id).map(|p| (p.id.clone(), p.title.clone())));
                let env = project.as_ref().map_or_else(|| self.stores.view_env(cx), |(id, _)| self.stores.project_env(id, cx));
                (env, project, None)
            }
        };
        let sync = Sync {
            owner,
            label,
            environment,
            project,
            disabled,
            presented: true,
        };
        self.voice.update(cx, |field, cx| field.sync(sync, cx));
    }

    /// Send while dictating finishes the recording and sends once the transcript lands.
    pub(super) fn submit_after_dictation(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.voice.read(cx).blocks_submission(cx) {
            return false;
        }
        let composer = cx.entity().downgrade();
        let route_key = self.route_key.clone();
        let submit: Submit = Rc::new(move |_, window, cx| {
            let _ = composer.update(cx, |composer, cx| {
                if composer.route_key == route_key {
                    composer.submit(secondary, window, cx);
                }
            });
        });
        self.voice
            .update(cx, |field, cx| field.submit_after_dictation(submit, window, cx));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Levels, should_finish_on_release};
    use std::time::Duration;

    #[test]
    fn releasing_the_chord_finishes_holds_but_not_taps() {
        assert!(should_finish_on_release("hold", Duration::from_millis(10)));
        assert!(!should_finish_on_release("auto", Duration::from_millis(299)));
        assert!(should_finish_on_release("auto", Duration::from_millis(300)));
        assert!(!should_finish_on_release("toggle", Duration::from_secs(5)));
    }

    #[test]
    fn the_waveform_shifts_only_when_the_level_changes() {
        let mut levels = Levels::default();
        levels.push(0.5);
        levels.push(0.5);
        levels.push(0.25);
        let bars = levels.snapshot();
        assert_eq!(bars[22..], [0.5, 0.25]);
        assert_eq!(bars[21], 0.);
    }
}
