//! The server's resolved keybindings at runtime (`primaryServerKeybindingsAtom`): every rule
//! bound as a GPUI key binding, rebound whenever the config's keybindings change, the `when`
//! flags as key contexts, and labels read from the same rules so a custom binding changes them
//! all. The rules and their GPUI translation live in [`crate::model::keybindings`].

use crate::i18n::{t, t_text};
use crate::model::keybindings::{self as kb, Gate, Rule, WhenContext};
use crate::state::{Page, Route, Stores};
use gpui_kit::*;
use std::rc::Rc;

actions!(
    t3,
    [
        ChatFind,
        ThreadUndo,
        ThreadStop,
        ThreadRegenerateTitle,
        SteerQueuedMessage,
        EditQueuedMessage,
        SendAlternate,
        SendBackground,
        SendAndNewThread,
        ToggleModelPicker,
        ComposerMode,
        OpenFavoriteEditor,
        CopyPullRequestNumber,
        ToggleThreadPanel,
        TogglePreview,
        PreviewRefresh,
        PreviewFocusUrl,
        PreviewZoomIn,
        PreviewZoomOut,
        PreviewResetZoom,
        PreviewFind,
        ThemeSelect,
        ToggleThemeEditor,
        AppearanceCycle,
        ComposerHost,
        ComposerCycleHost,
        ReopenClosed,
        ToggleFilePicker,
        ToggleProjectSearch,
        Dictation
    ]
);

/// `thread.jump.N`: the Nth thread the sidebar shows (0-based here).
#[derive(Clone, PartialEq, serde::Deserialize, Action)]
#[action(namespace = t3, no_json)]
pub struct ThreadJump {
    pub index: usize,
}

/// `usage.cost`, `usage.period.week`, ...: the Usage page's own chords.
#[derive(Clone, PartialEq, serde::Deserialize, Action)]
#[action(namespace = t3, no_json)]
pub struct UsageShortcut {
    pub command: String,
}

/// `script.<id>.run`: the open project's script.
#[derive(Clone, PartialEq, serde::Deserialize, Action)]
#[action(namespace = t3, no_json)]
pub struct RunScript {
    pub id: String,
}

/// A command whose feature this client does not have yet; running it says so.
#[derive(Clone, PartialEq, serde::Deserialize, Action)]
#[action(namespace = t3, no_json)]
pub struct NotPorted {
    pub command: String,
}

pub const MAC: bool = cfg!(target_os = "macos");

/// The action a command runs. Every command gets one, so a binding claims its chord as it
/// does on the web even where the feature is missing.
fn action_for(command: &str) -> Box<dyn Action> {
    use super::model_picker as picker;
    use super::terminal as term;
    if let Some(index) = kb::thread_jump_index(command) {
        return Box::new(ThreadJump { index });
    }
    if let Some(index) = kb::model_picker_jump_index(command) {
        return Box::new(picker::Jump { index });
    }
    if let Some(id) = kb::script_id(command) {
        return Box::new(RunScript { id: id.to_owned() });
    }
    if command.starts_with("usage.") && command != "usage.open" {
        return Box::new(UsageShortcut {
            command: command.to_owned(),
        });
    }
    match command {
        "sidebar.toggle" => Box::new(super::ToggleSidebar),
        "navigation.back" => Box::new(super::GoBack),
        "navigation.forward" => Box::new(super::GoForward),
        "terminal.toggle" => Box::new(term::ToggleTerminal),
        "terminal.split" => Box::new(term::SplitTerminal),
        "terminal.splitVertical" => Box::new(term::SplitTerminalVertical),
        "terminal.new" => Box::new(term::NewTerminal),
        "terminal.close" => Box::new(term::CloseTerminal),
        "terminal.previous" => Box::new(term::PreviousTerminal),
        "terminal.next" => Box::new(term::NextTerminal),
        "rightPanel.toggle" => Box::new(super::ToggleRightPanel),
        "rightPanel.new" => Box::new(super::NewPanelSurface),
        "rightPanel.toggleMaximized" => Box::new(super::ToggleRightPanelMaximized),
        "rightPanel.close" => Box::new(super::ClosePanelSurface),
        "threadPanel.toggle" => Box::new(ToggleThreadPanel),
        "diff.toggle" => Box::new(super::ToggleDiff),
        "preview.toggle" => Box::new(TogglePreview),
        "preview.refresh" => Box::new(PreviewRefresh),
        "preview.focusUrl" => Box::new(PreviewFocusUrl),
        "preview.zoomIn" => Box::new(PreviewZoomIn),
        "preview.zoomOut" => Box::new(PreviewZoomOut),
        "preview.resetZoom" => Box::new(PreviewResetZoom),
        "preview.find" => Box::new(PreviewFind),
        "commandPalette.toggle" => Box::new(super::TogglePalette),
        "usage.open" => Box::new(super::OpenUsage),
        "theme.select" => Box::new(ThemeSelect),
        "themeEditor.toggle" => Box::new(ToggleThemeEditor),
        "appearance.cycle" => Box::new(AppearanceCycle),
        "composer.sendAlternate" => Box::new(SendAlternate),
        "composer.sendBackground" => Box::new(SendBackground),
        "composer.sendAndNewThread" => Box::new(SendAndNewThread),
        "composer.mode" => Box::new(ComposerMode),
        "composer.host" => Box::new(ComposerHost),
        "composer.cycleHost" => Box::new(ComposerCycleHost),
        "chat.new" => Box::new(super::NewThread),
        "chat.newLocal" => Box::new(super::NewThreadInProject),
        "chat.newWithoutProject" => Box::new(super::NewThreadWithoutProject),
        "chat.find" => Box::new(ChatFind),
        "editor.openFavorite" => Box::new(OpenFavoriteEditor),
        "modelPicker.toggle" => Box::new(ToggleModelPicker),
        "modelPicker.previousProvider" => Box::new(picker::PreviousProvider),
        "modelPicker.nextProvider" => Box::new(picker::NextProvider),
        "pullRequest.copyNumber" => Box::new(CopyPullRequestNumber),
        "thread.stop" => Box::new(ThreadStop),
        "thread.steerQueuedMessage" => Box::new(SteerQueuedMessage),
        "thread.editQueuedMessage" => Box::new(EditQueuedMessage),
        "thread.previous" => Box::new(super::PreviousThread),
        "thread.next" => Box::new(super::NextThread),
        "thread.copyReference" => Box::new(super::CopyThreadReference),
        "thread.settle" => Box::new(super::SettleThread),
        "thread.pin" => Box::new(super::PinThread),
        "thread.regenerateTitle" => Box::new(ThreadRegenerateTitle),
        "thread.undo" => Box::new(ThreadUndo),
        "composer.stash" => Box::new(super::composer::stash::StashPrompt),
        "composer.dictation" => Box::new(Dictation),
        "view.reopenClosed" => Box::new(ReopenClosed),
        "filePicker.toggle" => Box::new(ToggleFilePicker),
        "projectSearch.toggle" => Box::new(ToggleProjectSearch),
        other => Box::new(NotPorted {
            command: other.to_owned(),
        }),
    }
}

/// What a command without a native feature says, as the palette's rows for them do.
fn missing_feature(command: &str) -> &'static str {
    match command {
        "workspace.focusNext" | "workspace.focusPrevious" => "Workspace area focus is",
        "composer.effort" | "composer.increaseEffort" | "composer.decreaseEffort" => {
            "The composer's effort control is"
        }
        "composer.workspace" => "The composer's workspace control is",
        "composer.branch" => "Branch switching is",
        "composer.previousWorktree" => "Switching worktrees is",
        _ => "This shortcut's command is",
    }
}

/// The resolved rules, and where our block of bindings sits in the keymap.
struct Keymap {
    rules: Rc<Vec<Rule>>,
    revision: Option<u64>,
    start: usize,
    count: usize,
    /// `keybindingsUpdated` events seen, and the last warning with when it showed.
    events: u64,
    warned: Option<(String, std::time::Instant)>,
}

impl Global for Keymap {}

/// Binds the default rules, then follows the server's: call once the app's own fixed
/// bindings (gpui-kit's, quit, list navigation) are in the keymap.
pub fn init(cx: &mut App) {
    let start = cx.key_bindings().borrow().bindings().len();
    cx.set_global(Keymap {
        rules: Rc::new(kb::defaults().to_vec()),
        revision: None,
        start,
        count: 0,
        events: 0,
        warned: None,
    });
    apply(kb::defaults().to_vec(), cx);
    let stores = Stores::get(cx);
    cx.observe(&stores.config, |config, cx| {
        let config = &config.read(cx).config;
        let (revision, events) = (config.keybindings_revision, config.keybindings_events);
        let issue = keybindings_issue(&config.issues);
        let rules = (cx.global::<Keymap>().revision != Some(revision))
            .then(|| kb::merge_with_defaults(&kb::rules_from_json(&config.keybindings)));
        if cx.global::<Keymap>().events != events {
            cx.global_mut::<Keymap>().events = events;
            if let Some(message) = issue {
                warn_invalid_config(message, cx);
            }
        }
        if let Some(rules) = rules {
            cx.global_mut::<Keymap>().revision = Some(revision);
            apply(rules, cx);
        }
    })
    .detach();
}

/// The first `keybindings.*` issue's message.
fn keybindings_issue(issues: &serde_json::Value) -> Option<String> {
    issues.as_array()?.iter().find_map(|issue| {
        let kind = issue.get("kind")?.as_str()?;
        kind.starts_with("keybindings.")
            .then(|| issue.get("message")?.as_str().map(str::to_owned))?
    })
}

/// `startKeybindingsUpdateToasts`: an invalid `keybindings.json` warns, once per message
/// within two seconds (a save and the file watcher publish the same change).
fn warn_invalid_config(message: String, cx: &mut App) {
    const COOLDOWN: std::time::Duration = std::time::Duration::from_secs(2);
    let now = std::time::Instant::now();
    let keymap = cx.global_mut::<Keymap>();
    if keymap
        .warned
        .as_ref()
        .is_some_and(|(last, at)| *last == message && now.duration_since(*at) < COOLDOWN)
    {
        return;
    }
    keymap.warned = Some((message.clone(), now));
    let stores = Stores::get(cx);
    let mut toast = crate::state::Toast::new(
        Some(crate::state::ToastKind::Warning),
        t("Invalid keybindings configuration"),
    )
    .action(t_text("Open {1}", &["keybindings.json"], None), move |_, _, cx| {
        open_keybindings_file(&stores, cx)
    });
    toast.description = Some(message.into());
    toast.stacked = true;
    Stores::get(cx).show_toast(toast, cx);
}

/// `openInPreferredEditor(keybindingsConfigPath)`.
pub fn open_keybindings_file(stores: &Stores, cx: &mut App) {
    let config = &stores.config.read(cx).config;
    let path = config
        .raw
        .get("keybindingsConfigPath")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let available: Vec<String> = config
        .raw
        .get("availableEditors")
        .and_then(serde_json::Value::as_array)
        .map(|e| {
            e.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let last = stores.prefs.read(cx).prefs.last_editor.clone();
    let editor = super::details::preferred_editor(last.as_deref(), &available);
    let (Some(path), Some(editor)) = (path, editor) else {
        let toast = crate::state::Toast::error(t("Unable to open keybindings file"))
            .error_description(t("The keybindings file was not opened."));
        stores.show_toast(toast, cx);
        return;
    };
    let reply = stores.client.call_with_reply(
        "shell.openInEditor",
        serde_json::json!({"cwd": path, "editor": editor}),
    );
    let stores = stores.clone();
    cx.spawn(async move |cx| {
        let error = match reply.recv().await {
            Ok(Ok(_)) => return,
            Ok(Err(error)) => error,
            Err(_) => t("The keybindings file was not opened."),
        };
        cx.update(|cx| {
            let toast = crate::state::Toast::error(t("Unable to open keybindings file"))

                .error_description(error);
            stores.show_toast(toast, cx);
        });
    })
    .detach();
}

/// Replaces our block of bindings, keeping every other binding (gpui-kit's, even ones added
/// after ours) in place. `bind_keys` only adds, so the keymap is rebuilt.
fn apply(rules: Vec<Rule>, cx: &mut App) {
    let bindings: Vec<KeyBinding> = kb::gpui_bindings(&rules, MAC)
        .into_iter()
        .filter_map(|binding| {
            let predicate = match binding.gate {
                Gate::Always => None,
                Gate::When(predicate) => Some(Rc::new(predicate)),
                Gate::Never => return None,
            };
            KeyBinding::load(
                &binding.keystroke,
                action_for(&binding.command),
                predicate,
                false,
                None,
                cx,
            )
            .ok()
        })
        .collect();
    let (start, count) = {
        let keymap = cx.global::<Keymap>();
        (keymap.start, keymap.count)
    };
    let existing: Vec<KeyBinding> = cx.key_bindings().borrow().bindings().cloned().collect();
    let end = (start + count).min(existing.len());
    let start = start.min(end);
    let kept: Vec<KeyBinding> = existing[..start]
        .iter()
        .chain(&existing[end..])
        .cloned()
        .collect();
    let start = kept.len();
    let count = bindings.len();
    cx.clear_key_bindings();
    cx.bind_keys(kept);
    cx.bind_keys(bindings);
    let keymap = cx.global_mut::<Keymap>();
    keymap.rules = Rc::new(rules);
    keymap.start = start;
    keymap.count = count;
    cx.refresh_windows();
}

/// The resolved rules (`primaryServerKeybindingsAtom`).
pub fn rules(cx: &App) -> Rc<Vec<Rule>> {
    cx.try_global::<Keymap>()
        .map(|keymap| keymap.rules.clone())
        .unwrap_or_else(|| Rc::new(kb::defaults().to_vec()))
}

/// The flags every label and resolution starts from (`resolveContext`).
pub fn context() -> WhenContext {
    WhenContext::new(MAC)
}

/// `shortcutLabelForCommand` with the default context.
pub fn label(command: &str, cx: &App) -> Option<String> {
    label_in(command, context(), cx)
}

/// `shortcutLabelForCommand` with the caller's flags, as `{ context: { terminalFocus: true } }`.
pub fn label_in(command: &str, context: WhenContext, cx: &App) -> Option<String> {
    kb::label_for_command(&rules(cx), command, &context)
}

/// `"{label} ({shortcut})"`, or the label alone while the command has no shortcut.
pub fn titled(text: &str, command: &str, cx: &App) -> String {
    with_shortcut(text, label(command, cx))
}

pub fn with_shortcut(text: &str, shortcut: Option<String>) -> String {
    match shortcut {
        Some(shortcut) => format!("{text} ({shortcut})"),
        None => text.to_owned(),
    }
}

/// `MenuShortcut`: a menu row's chord, at its end.
pub fn menu_shortcut(label: String, cx: &App) -> Div {
    use super::widgets::Typography;
    div()
        .flex_none()
        .ml_auto()
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(crate::theme::extra(cx).secondary_label)
        .child(super::tracked::tracked(label, 0.1))
}

/// The web's flat context from a GPUI context stack: every identifier on the focused
/// element's path, with GPUI's own text fields as `editableFocus`.
pub fn context_of(stack: &[KeyContext]) -> WhenContext {
    let mut context = context();
    for entry in stack {
        if let Some(primary) = entry.primary() {
            context = context.set(&primary.key, true);
        }
        for secondary in entry.secondary().filter(|e| e.value.is_none()) {
            context = context.set(&secondary.key, true);
        }
        if entry.contains("Input") {
            context = context.set("editableFocus", true);
        }
    }
    context
}

/// `resolveShortcutCommand` for a keystroke the keymap does not see, in the window's context.
pub fn resolve(keystroke: &Keystroke, context: &WhenContext, cx: &App) -> Option<String> {
    kb::resolve(keystroke, &rules(cx), context).map(str::to_owned)
}

/// The `thread.jump.N` label the sidebar's jump hints show.
pub fn thread_jump_label(index: usize, cx: &App) -> Option<String> {
    kb::THREAD_JUMP_COMMANDS
        .get(index)
        .and_then(|command| label(command, cx))
}

/// `shouldShowThreadJumpHintsForModifiers` in the focused element's context.
pub fn shows_thread_jump_hints(modifiers: &Modifiers, window: &Window, cx: &App) -> bool {
    kb::shows_thread_jump_hints(modifiers, &rules(cx), &context_of(&window.context_stack()))
}

/// `composerRequiresModifier`: the send preference wants a modifier for this prompt.
pub fn composer_requires_modifier(send_shortcut: Option<&str>, prompt: &str) -> bool {
    send_shortcut == Some("mod-enter")
        || (send_shortcut == Some("mod-enter-multiline") && prompt.contains(['\r', '\n']))
}

impl super::Workspace {
    /// The root's key context: `Workspace` and the web's route and panel flags.
    pub(super) fn key_context(&self, cx: &App) -> KeyContext {
        let mut context = KeyContext::default();
        context.add("Workspace");
        let stores = &self.stores;
        let view = stores.nav.read(cx).view().clone();
        let route = stores.nav.read(cx).route.clone();
        let layout = stores.layout.read(cx);
        let terminal_key = view.panel_key();
        if layout.terminal_open(&terminal_key) {
            context.add("terminalOpen");
        }
        if let Some(key) = super::right_panel::panel_key(stores, cx)
            && let Some(panel) = layout.panel(&key).filter(|panel| panel.is_open)
        {
            context.add("rightPanelOpen");
            if matches!(
                panel.active(),
                Some(crate::model::right_panel::Surface::Browser { .. })
            ) {
                context.add("previewOpen");
            }
        }
        if route == Route::Page(Page::Usage) {
            context.add("usagePageOpen");
        }
        match &view {
            Route::Draft { .. } => context.add("draftThreadRoute"),
            Route::Thread(id) => {
                let thread = stores.thread.read(cx);
                if thread.thread_id.as_deref() == Some(id.as_str())
                    && thread.detail.active_run().is_some()
                {
                    context.add("turnRunning");
                }
            }
            Route::Settings | Route::Page(_) => {}
        }
        context
    }

    /// Handlers for the commands the window runs wherever focus is.
    pub(super) fn command_handlers(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, jump: &ThreadJump, _, cx| {
            if !this.jump_thread(jump.index, cx) {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &ThreadStop, _, cx| {
            if !this
                .composer
                .update(cx, |composer, cx| composer.stop_turn(cx))
            {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &ThreadRegenerateTitle, _, cx| {
            if let Some(id) = this.current_thread(cx) {
                this.stores.dispatch(crate::commands::regenerate_title(&id));
            }
        }))
        .on_action(cx.listener(|this, _: &SteerQueuedMessage, _, cx| {
            if !this.composer.read(cx).steer_first_queued(cx) {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleModelPicker, _, cx| {
            this.composer
                .update(cx, |composer, cx| composer.open_model_picker(cx))
        }))
        // `composer.host` / `composer.cycleHost`: "Run on" while a draft offers machines.
        .on_action(|_: &ComposerHost, _, cx| {
            if !super::details::strip::open_host(cx) {
                cx.propagate();
            }
        })
        .on_action(|_: &ComposerCycleHost, _, cx| {
            if !super::details::strip::cycle_host(cx) {
                cx.propagate();
            }
        })
        .on_action(cx.listener(|this, _: &ComposerMode, _, cx| {
            this.composer
                .update(cx, |composer, cx| composer.open_mode_menu(cx))
        }))
        .on_action(cx.listener(|this, _: &ToggleThreadPanel, window, cx| {
            this.chat
                .update(cx, |chat, cx| chat.toggle_details(window, cx))
        }))
        .on_action(cx.listener(|this, _: &OpenFavoriteEditor, _, cx| {
            if !super::details::open_favorite_editor(&this.stores, cx) {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &TogglePreview, _, cx| {
            super::right_panel::toggle_preview(&this.stores, cx)
        }))
        .on_action(cx.listener(|this, _: &ThemeSelect, window, cx| {
            this.palette_open = true;
            this.palette.update(cx, |palette, cx| {
                palette.reset(window, cx);
                palette.open_item("action:change-theme", window, cx);
            });
            cx.notify();
        }))
        .on_action(
            cx.listener(|this, _: &AppearanceCycle, _, cx| cycle_appearance(&this.stores, cx)),
        )
        .on_action(|_: &ToggleThemeEditor, window, cx| {
            super::settings::theme_editor::toggle(window, cx)
        })
        // The sidebar's keystroke interceptor undoes (`sidebar::intercept_undo`); when it
        // does not, the chord is still `thread.undo`'s and runs nothing else, as on the web.
        .on_action(|_: &ThreadUndo, _, _| {})
        .on_action(cx.listener(|this, action: &RunScript, _, cx| {
            if !super::details::scripts::run_by_id(&this.stores, &action.id, cx) {
                cx.propagate();
            }
        }))
        // `ReopenClosedViewShortcut`: nothing to reopen leaves the chord to whatever else has it.
        .on_action(cx.listener(|this, _: &ReopenClosed, _, cx| {
            if !super::right_panel::reopen_closed(&this.stores, cx) {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleFilePicker, window, cx| {
            this.toggle_search(super::right_panel::search::Mode::Files, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ToggleProjectSearch, window, cx| {
            this.toggle_search(super::right_panel::search::Mode::Content, window, cx)
        }))
        .on_action(cx.listener(|this, action: &NotPorted, _, cx| {
            this.stores.notify_error(
                format!(
                    "{} not available in the native desktop client yet.",
                    missing_feature(&action.command)
                ),
                cx,
            )
        }))
    }

    /// `toggleOverlay`: the file picker or content search, in the palette's place.
    pub(super) fn toggle_search(
        &mut self,
        mode: super::right_panel::search::Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from_palette = self.palette_open;
        if from_palette {
            self.palette.update(cx, |palette, cx| palette.dismiss(cx));
            self.palette_open = false;
        }
        super::right_panel::search::toggle(mode, from_palette.then(back_to_palette), window, cx);
        cx.notify();
    }

    /// `thread.jump.N`: the Nth row the sidebar shows.
    fn jump_thread(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        self.sidebar.update(cx, |sidebar, cx| sidebar.jump(index, cx))
    }
}

/// A search opened from the palette goes back to it (`escapeLabel` "Back").
pub(super) fn back_to_palette() -> super::right_panel::search::Back {
    Rc::new(|window, cx| window.dispatch_action(Box::new(super::TogglePalette), cx))
}

/// `appearance.cycle`: System, Light, Dark, with the web's brief notice.
fn cycle_appearance(stores: &Stores, cx: &mut App) {
    use crate::prefs::ThemePreference;
    let next = match stores.prefs.read(cx).prefs.theme {
        ThemePreference::System => ThemePreference::Light,
        ThemePreference::Light => ThemePreference::Dark,
        ThemePreference::Dark => ThemePreference::System,
    };
    let title = match next {
        ThemePreference::System => "Appearance: System",
        ThemePreference::Light => "Appearance: Light",
        ThemePreference::Dark => "Appearance: Dark",
    };
    crate::theme::set_mode(next, cx);
    let toast =
        crate::state::Toast::new(None, title).timeout(std::time::Duration::from_millis(1500));
    stores.show_toast(toast, cx);
}
