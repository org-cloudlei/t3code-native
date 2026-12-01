//! Settings → SnapShots (`SnapShotSettings.tsx`, `useSnapShotShortcutRecorder.tsx`): turning
//! capture on through setup, app text, the capture shortcut, its sound and its effects.

mod config;
pub mod logic;
mod setup;

use super::kit;
use crate::i18n::{t, t_ctx, t_jsx, t_with};
use crate::model::keybinding_rows::{command_label, recorded_keybinding};
use crate::model::keybindings::parse_shortcut;
use crate::snapshot::app::SnapShotStore;
use crate::snapshot::runtime;
use crate::snapshot::service::Sound;
use crate::snapshot::shortcut::{self, Modifier, Platform, SnapShotShortcut};
use crate::snapshot::state::{Availability, Mode, SetupAction, State};
use crate::state::Stores;
use crate::ui::popup;
use crate::ui::widgets::{Typography, kbd, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use logic::Step;
use serde_json::{Value, json};

const MAC: bool = cfg!(target_os = "macos");

#[derive(Clone, Debug, PartialEq)]
enum Check {
    Idle,
    Checking {
        shortcut: SnapShotShortcut,
        saved: SnapShotShortcut,
    },
    Checked {
        shortcut: SnapShotShortcut,
        saved: SnapShotShortcut,
        availability: Availability,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Wizard {
    initial: Step,
    was_enabled: bool,
}

/// The dialog's own state (`SnapShotSetupDialog`'s `useState`s).
#[derive(Clone, Debug, PartialEq)]
struct Dialog {
    step: Step,
    checking: bool,
    checked: bool,
    config_busy: bool,
    advanced: bool,
}

/// A shortcut field that records the next chord or modifier pair.
pub(super) struct Recorder {
    focus: FocusHandle,
    recording: bool,
    request: u64,
    blur: Option<Subscription>,
}

impl Recorder {
    fn new(cx: &mut App) -> Self {
        Recorder {
            focus: cx.focus_handle(),
            recording: false,
            request: 0,
            blur: None,
        }
    }
}

pub struct SnapShotPane {
    stores: Stores,
    store: Entity<SnapShotStore>,
    candidate: SnapShotShortcut,
    rendered_saved: SnapShotShortcut,
    check: Check,
    check_id: u64,
    busy: bool,
    setup_error: Option<(String, String)>,
    wizard: Option<Wizard>,
    dialog: Option<Dialog>,
    recorder: Recorder,
    config: config::Config,
    resume: Option<bool>,
    _subscriptions: Vec<Subscription>,
}

/// The pane, made once per window.
pub fn pane(cx: &mut App) -> Option<Entity<SnapShotPane>> {
    struct PaneGlobal(Entity<SnapShotPane>);
    impl gpui_kit::Global for PaneGlobal {}
    if let Some(pane) = cx.try_global::<PaneGlobal>() {
        return Some(pane.0.clone());
    }
    let store = crate::snapshot::app::store(cx)?;
    let pane = cx.new(|cx| SnapShotPane::new(store, cx));
    cx.set_global(PaneGlobal(pane.clone()));
    Some(pane)
}

fn resume_path() -> std::path::PathBuf {
    crate::snapshot::store::default_directory().join("setup-resume")
}

/// `readSnapShotSetupResume`: macOS can quit the app from a permission prompt.
fn read_resume() -> Option<bool> {
    match std::fs::read_to_string(resume_path()).ok()?.trim() {
        "enabled" => Some(true),
        "disabled" => Some(false),
        _ => None,
    }
}

fn save_resume(was_enabled: bool) {
    let path = resume_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, if was_enabled { "enabled" } else { "disabled" });
}

fn clear_resume() {
    let _ = std::fs::remove_file(resume_path());
}

impl SnapShotPane {
    fn new(store: Entity<SnapShotStore>, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let saved = crate::snapshot::service::Settings::from_client(&stores.prefs.read(cx).prefs.client).shortcut;
        let view = cx.entity().downgrade();
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&stores.prefs, |this, _, cx| this.sync_saved(cx)),
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            // A focused shortcut field takes keys before the keymap (`data-keybinding-capture`).
            cx.intercept_keystrokes(move |event, window, cx| {
                let taken = view
                    .update(cx, |this, cx| this.record_key(&event.keystroke, window, cx))
                    .unwrap_or(false);
                if taken {
                    cx.stop_propagation();
                }
            }),
        ];
        store.update(cx, |store, cx| store.refresh(None, cx));
        SnapShotPane {
            stores,
            store,
            candidate: saved.clone(),
            rendered_saved: saved,
            check: Check::Idle,
            check_id: 0,
            busy: false,
            setup_error: None,
            wizard: None,
            dialog: None,
            recorder: Recorder::new(cx),
            config: config::Config::new(cx),
            resume: read_resume(),
            _subscriptions: subscriptions,
        }
    }

    fn settings(&self, cx: &App) -> crate::snapshot::service::Settings {
        crate::snapshot::service::Settings::from_client(&self.stores.prefs.read(cx).prefs.client)
    }

    fn state<'a>(&self, cx: &'a App) -> Option<&'a State> {
        self.store.read(cx).state.as_ref()
    }

    /// Hydration can hand back an equal shortcut; only a different one resets the edit.
    fn sync_saved(&mut self, cx: &mut Context<Self>) {
        let saved = self.settings(cx).shortcut;
        if !shortcut::same_for_platform(&saved, &self.rendered_saved, MAC) {
            self.rendered_saved = saved.clone();
            self.candidate = saved;
            self.check = Check::Idle;
        }
        cx.notify();
    }

    fn wizard(&self, cx: &App) -> Option<Wizard> {
        self.wizard.or_else(|| {
            let state = self.state(cx)?;
            (state.mac_permissions.is_some() && self.dialog.is_none())
                .then_some(())
                .and(self.resume)
                .map(|was_enabled| Wizard {
                    initial: Step::Access,
                    was_enabled,
                })
        })
    }

    fn report_error(&mut self, title: String, message: String, cx: &mut Context<Self>) {
        self.setup_error = Some((title.clone(), message.clone()));
        if self.wizard.is_none() {
            self.stores.show_toast(
                crate::model::toast::Toast::new(Some(crate::model::toast::ToastKind::Error), title)
                    .description(message),
                cx,
            );
        }
        cx.notify();
    }

    /// `refreshState`: the new state, or `None` when this read did not land.
    fn refresh(&self, done: impl FnOnce(Option<State>, &mut App) + 'static, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.refresh(Some(Box::new(done)), cx));
    }

    fn save(&mut self, patch: Vec<(&'static str, Value)>, then: impl FnOnce(&mut Self, Option<State>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        self.setup_error = None;
        self.stores.prefs.update(cx, |store, cx| {
            store.update(
                |prefs| {
                    for (key, value) in patch {
                        if value == super::client_default(key) {
                            prefs.client.remove(key);
                        } else {
                            prefs.client.insert(key.into(), value);
                        }
                    }
                },
                cx,
            )
        });
        let settings = self.settings(cx);
        let service = self.store.read(cx).service.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            service.configure(settings).await;
            let state = service.state().await;
            let _ = weak.update(cx, |this, cx| {
                this.store.update(cx, |store, cx| {
                    store.state = Some(state.clone());
                    store.refresh_error = None;
                    cx.notify();
                });
                then(this, Some(state), cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn setup(&mut self, action: SetupAction, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.setup_error = None;
        if let Some(wizard) = self.wizard(cx)
            && self.state(cx).is_some_and(|s| s.mac_permissions.is_some())
            && matches!(action, SetupAction::AllowScreenRecording | SetupAction::AllowAccessibility)
        {
            save_resume(wizard.was_enabled);
        }
        let service = self.store.read(cx).service.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime::spawn(async move {
                let result = service.setup(action).await;
                (result, service.state().await)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let (result, state) = result;
                this.store.update(cx, |store, cx| {
                    store.state = Some(state);
                    cx.notify();
                });
                if let Err(message) = result {
                    let title = if action == SetupAction::RetryShortcut {
                        t("Couldn't open shortcut permissions")
                    } else {
                        t("Couldn't complete capture setup")
                    };
                    this.report_error(title, message, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn check_shortcut(&mut self, shortcut: SnapShotShortcut, cx: &mut Context<Self>) {
        self.check_id += 1;
        let id = self.check_id;
        self.candidate = shortcut.clone();
        let saved = self.settings(cx).shortcut;
        if shortcut::keybinding_conflict(&shortcut, &crate::ui::keys::rules(cx), MAC).is_some() {
            cx.notify();
            return;
        }
        self.check = Check::Checking {
            shortcut: shortcut.clone(),
            saved: saved.clone(),
        };
        let service = self.store.read(cx).service.clone();
        let candidate = shortcut.clone();
        cx.spawn(async move |this, cx| {
            let availability = runtime::spawn(async move { service.check_shortcut(&candidate).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.check_id == id {
                    this.check = Check::Checked {
                        shortcut,
                        saved,
                        availability,
                    };
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The check, while it still answers for this candidate and this saved shortcut.
    fn current_check(&self, cx: &App) -> Check {
        let saved = self.settings(cx).shortcut;
        match &self.check {
            Check::Idle => Check::Idle,
            Check::Checking { shortcut, saved: at } | Check::Checked { shortcut, saved: at, .. }
                if shortcut::same_for_platform(shortcut, &self.candidate, MAC)
                    && shortcut::same_for_platform(at, &saved, MAC) =>
            {
                self.check.clone()
            }
            _ => Check::Idle,
        }
    }

    fn managed(&self, cx: &App) -> bool {
        self.state(cx).is_some_and(|s| {
            matches!(
                s.linux_backend,
                Some(crate::snapshot::state::Backend::Niri | crate::snapshot::state::Backend::Hyprland)
            )
        })
    }

    fn changed(&self, cx: &App) -> bool {
        !self.managed(cx) && !shortcut::same_for_platform(&self.candidate, &self.settings(cx).shortcut, MAC)
    }

    fn can_save_shortcut(&self, cx: &App) -> bool {
        self.changed(cx)
            && shortcut::keybinding_conflict(&self.candidate, &crate::ui::keys::rules(cx), MAC).is_none()
            && matches!(self.current_check(cx), Check::Checked { availability: Availability { available: true, .. }, .. })
    }

    /// The status line under the shortcut (`shortcutStatus`).
    fn shortcut_status(&self, cx: &App) -> Option<String> {
        if self.recorder.recording {
            return Some(t("Press your shortcut. Esc cancels."));
        }
        let rules = crate::ui::keys::rules(cx);
        if self.changed(cx)
            && let Some(command) = shortcut::keybinding_conflict(&self.candidate, &rules, MAC)
        {
            return Some(t_with(
                "T3 Code already uses this for \"{command}\".",
                &[("command", &command_label(command))],
            ));
        }
        match self.current_check(cx) {
            Check::Checking { .. } => return Some(t("Checking shortcut…")),
            Check::Checked { availability, .. } => {
                return if availability.available {
                    Some(t("Ready to save."))
                } else {
                    availability.message
                };
            }
            Check::Idle => {}
        }
        let state = self.state(cx);
        if let Some(state) = state
            && state.mode == Mode::Portal
            && state.shortcut_label.is_none()
            && self.display_shortcut(cx).pair().is_some()
        {
            return Some(t("Try a shortcut such as Ctrl+Shift+2."));
        }
        logic::shortcut_status(state)
    }

    fn display_shortcut(&self, cx: &App) -> SnapShotShortcut {
        if self.changed(cx) {
            self.candidate.clone()
        } else {
            self.state(cx)
                .map(|s| s.shortcut.clone())
                .unwrap_or_else(|| self.settings(cx).shortcut)
        }
    }

    // ---- The recorder -----------------------------------------------------------------------

    fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.recorder.recording {
            return;
        }
        self.recorder.request += 1;
        let request = self.recorder.request;
        self.check_id += 1;
        self.check = Check::Idle;
        self.config.error = None;
        self.recorder.focus.focus(window, cx);
        if self.recorder.blur.is_none() {
            self.recorder.blur = Some(cx.on_blur(&self.recorder.focus, window, |this, _, cx| this.stop_recording(cx)));
        }
        let service = self.store.read(cx).service.clone();
        service.set_shortcut_suppressed(true);
        if self.recorder.request == request {
            self.recorder.recording = true;
        }
        cx.notify();
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        self.recorder.request += 1;
        if self.recorder.recording {
            self.recorder.recording = false;
            self.store.read(cx).service.set_shortcut_suppressed(false);
        }
        cx.notify();
    }

    fn allow_pairs(&self, cx: &App) -> bool {
        self.config.recording_field() || self.state(cx).is_none_or(|s| s.mode != Mode::Portal)
    }

    fn record_key(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.recorder.recording || !self.recorder.focus.is_focused(window) || keystroke.key == "tab" {
            return false;
        }
        if keystroke.key == "escape" {
            self.stop_recording(cx);
            return true;
        }
        let modifiers = keystroke.modifiers;
        if !(modifiers.platform || modifiers.control || modifiers.alt || modifiers.shift) {
            return true;
        }
        let Some(next) = recorded_keybinding(keystroke, MAC).and_then(|input| parse_shortcut(&input)) else {
            return true;
        };
        self.stop_recording(cx);
        let recorded = SnapShotShortcut::Chord(next);
        if self.config.recording_field() {
            self.config.record(recorded, cx);
        } else {
            self.check_shortcut(recorded, cx);
        }
        true
    }

    fn record_modifiers(&mut self, event: &ModifiersChangedEvent, cx: &mut Context<Self>) {
        if !self.recorder.recording {
            return;
        }
        let held = [
            (event.modifiers.shift, Modifier::Shift),
            (event.modifiers.control, Modifier::Control),
            (event.modifiers.alt, Modifier::Alt),
            (event.modifiers.platform, Modifier::Meta),
        ];
        for (down, modifier) in held {
            if !down || crate::snapshot::pair_held(modifier) != Some(true) {
                continue;
            }
            if !self.allow_pairs(cx) || self.config.recording_field() {
                let message = t("Add a letter, number, or function key to your shortcut.");
                if self.config.recording_field() {
                    self.config.error = Some((message, None));
                } else {
                    let saved = self.settings(cx).shortcut;
                    self.check = Check::Checked {
                        shortcut: self.candidate.clone(),
                        saved,
                        availability: Availability::no(message),
                    };
                }
                cx.notify();
                return;
            }
            self.stop_recording(cx);
            self.check_shortcut(SnapShotShortcut::from_pair(modifier), cx);
            return;
        }
    }

    /// The field: the keys, or what to do with it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_recorder(
        &self,
        id: &'static str,
        shortcut: &SnapShotShortcut,
        label: Option<&str>,
        allow_pairs: bool,
        enabled: bool,
        on_start: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let display = label
            .and_then(shortcut::parse_desktop_label)
            .map(SnapShotShortcut::Chord)
            .unwrap_or_else(|| shortcut.clone());
        let recording = self.recorder.recording;
        let content: AnyElement = if recording {
            div().child(t("Press shortcut…")).into_any_element()
        } else if !allow_pairs && display.pair().is_some() {
            div().child(t("Choose shortcut")).into_any_element()
        } else {
            h_flex()
                .gap_1()
                .children(
                    shortcut::key_labels(&display, Platform::current())
                        .into_iter()
                        .map(|label| kbd(label, cx)),
                )
                .into_any_element()
        };
        let button = if recording {
            crate::ui::dialog::button_with(id, None, "", crate::ui::dialog::Variant::Ghost, enabled, cx)
                .bg(theme.secondary)
        } else {
            crate::ui::dialog::button_with(id, None, "", crate::ui::dialog::Variant::Outline, enabled, cx)
        };
        button
            .h(px(24.))
            .px(px(7.))
            .tw_xs()
            .track_focus(&self.recorder.focus)
            .child(content)
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                this.record_modifiers(event, cx)
            }))
            .when(enabled, |b| {
                b.on_click(cx.listener(move |this, _, window, cx| on_start(this, window, cx)))
            })
            .into_any_element()
    }

    fn open_setup(&mut self, requested: Option<Step>, cx: &mut Context<Self>) {
        if self.state(cx).is_none() || self.busy {
            return;
        }
        self.stop_recording(cx);
        self.check_id += 1;
        self.candidate = self.settings(cx).shortcut;
        self.check = Check::Idle;
        self.setup_error = None;
        self.busy = true;
        let enabled = self.settings(cx).enabled;
        self.refresh(
            {
                let weak = cx.entity().downgrade();
                move |state, cx| {
                    let _ = weak.update(cx, |this, cx| this.prepare_setup(state, requested, enabled, cx));
                }
            },
            cx,
        );
        cx.notify();
    }

    fn prepare_setup(&mut self, state: Option<State>, requested: Option<Step>, enabled: bool, cx: &mut Context<Self>) {
        let Some(current) = state else {
            self.busy = false;
            cx.notify();
            return;
        };
        let requested = if current.mac_permissions.is_some() {
            Some(Step::Access)
        } else {
            requested
        };
        if !enabled && logic::initial_step(&current, requested) != Step::Access {
            self.save(
                vec![("snapShotEnabled", json!(true))],
                move |this, state, cx| {
                    this.busy = false;
                    let initial = state.as_ref().map_or(Step::Access, |s| logic::initial_step(s, requested));
                    this.show_wizard(initial, false, cx);
                },
                cx,
            );
            return;
        }
        self.busy = false;
        self.show_wizard(logic::initial_step(&current, requested), enabled, cx);
    }

    fn show_wizard(&mut self, initial: Step, was_enabled: bool, cx: &mut Context<Self>) {
        let state = self.state(cx).cloned().unwrap_or_default();
        self.wizard = Some(Wizard { initial, was_enabled });
        self.dialog = Some(Dialog {
            step: logic::initial_step(&state, Some(initial)),
            checking: false,
            checked: false,
            config_busy: false,
            advanced: false,
        });
        cx.notify();
    }

    fn enable_for_setup(&mut self, then: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.setup_error = None;
        let settings = self.settings(cx);
        let state = self.state(cx).cloned();
        let was_enabled = self.wizard(cx).map_or(settings.enabled, |w| w.was_enabled);
        let service = self.store.read(cx).service.clone();
        let mac = state.as_ref().is_some_and(|s| s.mac_permissions.is_some());
        let direct = state.as_ref().is_some_and(|s| s.mode == Mode::Direct);
        let reuse = settings.enabled && state.as_ref().is_some_and(|s| s.message.is_none());
        let include = settings.include_accessibility;
        if mac {
            save_resume(was_enabled);
        }
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let tested = runtime::spawn({
                let service = service.clone();
                async move {
                    if mac {
                        service.setup(SetupAction::TestMacCapture).await?;
                    }
                    if direct {
                        service.request_permissions(include).await;
                    }
                    Ok::<(), String>(())
                }
            })
            .await;
            let _ = weak.update(cx, |this, cx| match tested {
                Err(message) => {
                    this.busy = false;
                    this.report_error(t("Couldn't verify capture access"), message, cx);
                    then(this, false, cx);
                }
                Ok(()) if reuse => {
                    let weak = cx.entity().downgrade();
                    this.refresh(
                        move |state, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.busy = false;
                                let ready = state.as_ref().is_some_and(logic::access_ready);
                                then(this, ready, cx);
                            });
                        },
                        cx,
                    );
                }
                Ok(()) => this.save(
                    vec![("snapShotEnabled", json!(true))],
                    |this, state, cx| {
                        this.busy = false;
                        let ready = state.as_ref().is_some_and(logic::access_ready);
                        then(this, ready, cx);
                    },
                    cx,
                ),
            });
        })
        .detach();
        cx.notify();
    }

    fn close_setup(&mut self, completed: bool, cx: &mut Context<Self>) {
        let Some(wizard) = self.wizard(cx) else { return };
        if self.busy {
            return;
        }
        let finish = |this: &mut Self, cx: &mut Context<Self>| {
            this.stop_recording(cx);
            this.setup_error = None;
            clear_resume();
            this.resume = None;
            this.wizard = None;
            this.dialog = None;
            this.config.reset();
            cx.notify();
        };
        if self.settings(cx).enabled && logic::disable_on_close(wizard.was_enabled, completed) {
            self.busy = true;
            self.save(
                vec![("snapShotEnabled", json!(false))],
                move |this, _, cx| {
                    this.busy = false;
                    finish(this, cx);
                },
                cx,
            );
            return;
        }
        finish(self, cx);
    }

    fn save_shortcut(&mut self, then: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        if !self.can_save_shortcut(cx) || self.busy {
            return;
        }
        self.busy = true;
        let candidate = self.candidate.to_json();
        self.save(
            vec![("snapShotShortcut", candidate)],
            |this, state, cx| {
                this.busy = false;
                let ok = state.is_some_and(|s| s.shortcut_registered || s.shortcut_pending == Some(true));
                then(this, ok, cx);
            },
            cx,
        );
    }

    fn save_accessibility(&mut self, include: bool, cx: &mut Context<Self>) {
        let enabled = self.settings(cx).enabled;
        let service = self.store.read(cx).service.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            if include && enabled {
                runtime::spawn(async move { service.request_permissions(true).await }).await;
            }
            let _ = weak.update(cx, |this, cx| {
                this.save(vec![("snapShotIncludeAccessibility", json!(include))], |_, _, _| {}, cx)
            });
        })
        .detach();
    }

    // ---- Rows -------------------------------------------------------------------------------

    fn render_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let settings = self.settings(cx);
        let state = self.state(cx).cloned();
        let refresh_error = self.store.read(cx).refresh_error.clone();
        let wizard = self.wizard(cx);
        let available = state.as_ref().is_some_and(|s| s.mode != Mode::Unavailable);
        let busy = self.busy;
        let status = if busy && wizard.is_none() {
            t("Updating capture settings…")
        } else if let Some((title, message)) = &refresh_error {
            format!("{title}. {message}")
        } else {
            logic::status(state.as_ref(), settings.enabled)
        };
        let setup_button = (settings.enabled && !logic::setup_complete(state.as_ref(), settings.include_accessibility))
            .then(|| {
                kit::outline_button_xs("snap-shot-setup", None, logic::setup_button_label(state.as_ref()), !busy, cx)
                    .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.open_setup(None, cx))))
            });
        let windows = state.as_ref().is_some_and(|s| s.windows);
        let enabled_row = kit::row("snap-shot-enabled", t("SnapShots"))
            .desc(logic::description(state.as_ref()))
            .status(status)
            .control(
                h_flex()
                    .gap_2()
                    .children(setup_button)
                    .child(kit::switch(
                        "snap-shot-enabled",
                        settings.enabled || wizard.is_some(),
                        available && !busy,
                        {
                            let view = cx.entity().downgrade();
                            move |checked, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    if !checked {
                                        this.save(vec![("snapShotEnabled", json!(false))], |_, _, _| {}, cx);
                                    } else if windows {
                                        this.save(vec![("snapShotEnabled", json!(true))], |_, _, _| {}, cx);
                                    } else {
                                        this.open_setup(None, cx);
                                    }
                                });
                            }
                        },
                        cx,
                    )),
            );
        let mut rows = vec![enabled_row.into_any_element()];
        if settings.enabled && available {
            rows.extend(self.render_capture_rows(&settings, state.as_ref(), cx));
        }
        rows
    }

    fn render_capture_rows(
        &mut self,
        settings: &crate::snapshot::service::Settings,
        state: Option<&State>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let busy = self.busy;
        let view = cx.entity().downgrade();
        let toggle = |key: &'static str| {
            let view = view.clone();
            move |checked: bool, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.save(vec![(key, json!(checked))], |_, _, _| {}, cx));
            }
        };
        let accessibility_unavailable = logic::accessibility_unavailable(state);
        let accessibility = kit::row("snap-shot-accessibility", t("Include app text"))
            .desc(t("Include text and controls when the app makes them available."))
            .when_some(accessibility_unavailable.clone(), |row, status| row.status(status))
            .control(kit::switch(
                "snap-shot-accessibility",
                accessibility_unavailable.is_none() && settings.include_accessibility,
                accessibility_unavailable.is_none(),
                {
                    let view = view.clone();
                    move |checked, _, cx| {
                        let _ = view.update(cx, |this, cx| this.save_accessibility(checked, cx));
                    }
                },
                cx,
            ));
        let managed = self.managed(cx);
        let changed = self.changed(cx);
        let picker = state.is_some_and(|s| s.linux_backend == Some(crate::snapshot::state::Backend::Picker));
        let shortcut_control: AnyElement = if managed {
            kit::outline_button_xs("snap-shot-change-shortcut", None, t_jsx("Change shortcut"), !busy, cx)
                .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.open_setup(Some(Step::Shortcut), cx))))
                .into_any_element()
        } else {
            let allow_pairs = state.is_none_or(|s| s.mode != Mode::Portal);
            let label = (!changed).then(|| state.and_then(|s| s.shortcut_label.clone())).flatten();
            let input = self.render_recorder(
                "snap-shot-shortcut-input",
                &self.display_shortcut(cx),
                label.as_deref(),
                allow_pairs,
                !busy,
                |this, window, cx| this.start_recording(window, cx),
                cx,
            );
            let saved = settings.shortcut.clone();
            let extra: Option<AnyElement> = if changed {
                let can_save = self.can_save_shortcut(cx);
                Some(
                    h_flex()
                        .gap_2()
                        .child(
                            crate::ui::dialog::button_with(
                                "snap-shot-shortcut-save",
                                None,
                                if busy { t("Saving…") } else { t("Save") },
                                crate::ui::dialog::Variant::Primary,
                                can_save && !busy,
                                cx,
                            )
                            .h(px(24.))
                            .px(px(7.))
                            .tw_xs()
                            .when(can_save && !busy, |b| {
                                b.on_click(cx.listener(|this, _, _, cx| this.save_shortcut(|_, _, _| {}, cx)))
                            }),
                        )
                        .child(
                            crate::ui::dialog::button_with(
                                "snap-shot-shortcut-cancel",
                                None,
                                t_jsx("Cancel"),
                                crate::ui::dialog::Variant::Ghost,
                                !busy,
                                cx,
                            )
                            .h(px(24.))
                            .px(px(7.))
                            .tw_xs()
                            .when(!busy, |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.stop_recording(cx);
                                    this.check_id += 1;
                                    this.candidate = saved.clone();
                                    this.check = Check::Idle;
                                    cx.notify();
                                }))
                            }),
                        )
                        .into_any_element(),
                )
            } else if let Some(state) = state.filter(|s| {
                s.mode == Mode::Portal && s.shortcut_can_retry != Some(false) && settings.shortcut.pair().is_none()
            }) {
                let enabled = !busy && state.shortcut_pending != Some(true);
                Some(
                    crate::ui::dialog::button_with(
                        "snap-shot-shortcut-permissions",
                        None,
                        t_jsx("Shortcut permissions"),
                        crate::ui::dialog::Variant::Ghost,
                        enabled,
                        cx,
                    )
                    .h(px(24.))
                    .px(px(7.))
                    .tw_xs()
                    .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.setup(SetupAction::RetryShortcut, cx))))
                    .into_any_element(),
                )
            } else {
                None
            };
            h_flex().gap_2().child(input).children(extra).into_any_element()
        };
        let shortcut_row = kit::row("snap-shot-shortcut", t("Capture shortcut"))
            .desc(if picker {
                t("Choose a window to capture from any app.")
            } else {
                t("Capture the window you're using without switching apps.")
            })
            .when_some((!managed).then(|| self.shortcut_status(cx)).flatten(), |row, status| row.status(status))
            .control(shortcut_control);
        let feedback = logic::feedback_unavailable(state);
        let flash = kit::row("snap-shot-flash", t("Capture flash"))
            .desc(t("Show a gentle cue on the captured window."))
            .when_some(feedback.clone(), |row, status| row.status(status))
            .control(kit::switch(
                "snap-shot-flash",
                feedback.is_none() && settings.flash,
                feedback.is_none(),
                toggle("snapShotFlash"),
                cx,
            ));
        let animations = kit::row("snap-shot-animations", t("Capture animations"))
            .desc(t("Animate captured windows into your draft."))
            .when_some(feedback.clone(), |row, status| row.status(status))
            .control(kit::switch(
                "snap-shot-animations",
                feedback.is_none() && settings.animations,
                feedback.is_none(),
                toggle("snapShotAnimations"),
                cx,
            ));
        vec![
            accessibility.into_any_element(),
            shortcut_row.into_any_element(),
            self.render_sound_row(settings, cx),
            flash.into_any_element(),
            animations.into_any_element(),
        ]
    }

    fn render_sound_row(&self, settings: &crate::snapshot::service::Settings, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selection = if !settings.play_sound {
            "off"
        } else if settings.sound == Sound::SoftPop {
            "soft-pop"
        } else {
            "camera-shutter"
        };
        let off = t_ctx("Off", "snapshot sound turned off");
        let click = t_ctx("Click", "name of a camera-shutter sound");
        let whoosh = whoosh_label;
        let label: AnyElement = match selection {
            "off" => div().child(off.clone()).into_any_element(),
            "soft-pop" => whoosh(theme.muted_foreground).into_any_element(),
            _ => div().child(click.clone()).into_any_element(),
        };
        let accent = theme.accent;
        let trigger = h_flex()
            .id("snap-shot-sound-trigger")
            .h(px(28.))
            .pl(px(9.))
            .pr(px(5.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(kit::control_bg(cx))
            .shadow(kit::shadow_xs())
            .tw_sm()
            .text_color(theme.foreground)
            .cursor_pointer()
            .hover(move |s| s.bg(accent.opacity(0.5)))
            .child(label)
            .child(lucide(Lucide::ChevronDown).size(px(14.)).text_color(theme.muted_foreground.opacity(0.7)));
        let view = cx.entity().downgrade();
        let menu = Popover::new("snap-shot-sound-menu")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                let item = |value: &'static str, label: AnyElement, play: Option<Sound>, cx: &App| {
                    let (view, popover) = (view.clone(), popover.clone());
                    let row = popup::item(SharedString::from(format!("snap-shot-sound-{value}")), cx)
                        .flex_1()
                        .child(
                            div()
                                .size(px(16.))
                                .flex_none()
                                .when(value == selection, |d| d.child(lucide(Lucide::Check).size(px(16.)))),
                        )
                        .child(label)
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                            let patch = match value {
                                "off" => vec![("snapShotPlaySound", json!(false))],
                                sound => vec![("snapShotPlaySound", json!(true)), ("snapShotSound", json!(sound))],
                            };
                            let _ = view.update(cx, |this, cx| this.save(patch, |_, _, _| {}, cx));
                        });
                    h_flex().gap_1().child(row).children(play.map(|sound| {
                        let name = if sound == Sound::SoftPop { t("Play Whoosh") } else { t("Play Click") };
                        popup::item(SharedString::from(format!("snap-shot-play-{value}")), cx)
                            .flex_none()
                            .tooltip(crate::ui::widgets::tip(name))
                            .child(lucide(Lucide::Play).size(px(16.)))
                            .on_click(move |_, _, _| crate::snapshot::sound::play(sound))
                    }))
                };
                popup::surface(cx)
                    .p_1()
                    .child(item("off", div().child(t_ctx("Off", "snapshot sound turned off")).into_any_element(), None, cx))
                    .child(item("soft-pop", whoosh(theme.muted_foreground).into_any_element(), Some(Sound::SoftPop), cx))
                    .child(item(
                        "camera-shutter",
                        div().child(t_ctx("Click", "name of a camera-shutter sound")).into_any_element(),
                        Some(Sound::CameraShutter),
                        cx,
                    ))
            });
        kit::row("snap-shot-sound", t("Capture sound"))
            .desc(t("Choose the sound played when capture starts."))
            .control(menu)
            .into_any_element()
    }
}

/// `Whoosh <span className="text-muted-foreground">(Default)</span>`.
fn whoosh_label(muted: Hsla) -> Div {
    use crate::i18n::Rich;
    fn plain(parts: &[Rich]) -> String {
        parts
            .iter()
            .map(|part| match part {
                Rich::Text(text) => text.clone(),
                Rich::Element { children, .. } => plain(children),
                Rich::Value(_) => String::new(),
            })
            .collect()
    }
    h_flex().gap_1().children(crate::i18n::t_parts("Whoosh <span>(Default)</span>").into_iter().filter_map(|part| match part {
        Rich::Element { children, .. } => Some(div().text_color(muted).child(plain(&children).trim().to_owned())),
        other => {
            let text = plain(&[other]).trim().to_owned();
            (!text.is_empty()).then(|| div().child(text))
        }
    }))
}

impl Render for SnapShotPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.recorder.recording && !self.recorder.focus.is_focused(window) && self.recorder.blur.is_none() {
            self.stop_recording(cx);
        }
        let rows = self.render_rows(cx);
        let dialog = self.render_setup(window, cx);
        v_flex()
            .child(kit::section(t("SnapShots")).children(rows))
            .children(dialog)
    }
}
