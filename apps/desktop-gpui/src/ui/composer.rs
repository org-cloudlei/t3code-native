//! The composer: `chat/ChatComposer.tsx`, `ComposerPrimaryActions.tsx`,
//! `ComposerPendingUserInputPanel.tsx`, `QueuedRunsControl.tsx` and `ProviderModelPicker.tsx`.

mod attachments;
pub(crate) mod chip;
mod chip_popover;
mod chip_tips;
mod history;
mod machines;
mod menu;
mod notices;
mod preview_annotation;
mod citation;
mod pr_preview;
mod pull_requests;
mod reply;
mod resume;
mod review;
mod search;
mod snapshot;
mod subagent_bar;
pub(crate) mod stash;
mod suggestion;
mod system_notices;
mod tokens;
mod usage_limits;
pub(crate) mod voice;
mod voice_setup;

use super::model_picker;
use super::widgets::{icon_button, lucide, tip};
use crate::commands::{self, DispatchMode};
use crate::i18n::{t, t_ctx, t_with};
use crate::state::{Route, Stores, ThreadStore};
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use super::widgets::Typography;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// The shell sequence, thread count and composer thread that `@` thread candidates were built for.
type MentionKey = (u64, usize, Option<String>, Vec<(String, String)>);

/// Per-draft choices that only reach the server with the next send.
#[derive(Clone, Default)]
struct DraftChoice {
    model: Option<Value>,
    runtime_mode: Option<String>,
}

/// The routed thread's composer, which "Add to chat" in a side chat writes into.
struct MainComposer(WeakEntity<ComposerView>);

impl Global for MainComposer {}

/// Tells the chat view the composer's height changed.
type OnResize = Rc<dyn Fn(&mut App)>;

pub struct ComposerView {
    stores: Stores,
    /// The thread this composer reads: the routed one's store, or a side chat's own.
    thread: Entity<ThreadStore>,
    /// A side chat's composer sends to its one thread whatever the route shows.
    fixed: Option<String>,
    input: Entity<TextareaState>,
    /// Draft text per route, like the web's composer draft store.
    drafts: HashMap<String, String>,
    choices: HashMap<String, DraftChoice>,
    route_key: String,
    sending: bool,
    stop_pending: bool,
    question_index: usize,
    answers: HashMap<String, Vec<String>>,
    question_collapsed: bool,
    /// The open `/`, `$` or `@` menu, and the trigger Escape last dismissed.
    menu: Option<menu::Menu>,
    dismissed: Option<search::Trigger>,
    menu_scroll: ScrollHandle,
    paths: menu::PathResults,
    path_task: Option<Task<()>>,
    /// `#` reads, and the machines the composer's environment links to for `@`.
    pull_requests: pull_requests::Lookup,
    linked_names: machines::LinkedNames,
    /// Workspace skill scans by provider instance and folder.
    snapshots: HashMap<String, menu::Snapshot>,
    snapshot_task: Option<Task<()>>,
    /// `/model` asks the picker to open on the next render.
    open_model_picker: bool,
    /// `composer.mode` asks the permissions menu to open on the next render.
    open_mode_menu: bool,
    /// `composer.sendBackground`: the draft starts its thread without opening it.
    background_launch: bool,
    /// References the composer inserted, by their prompt text, so a redo gets their chip back.
    remembered: HashMap<String, crate::model::prompt::TokenKind>,
    /// Thread records attached per route (`threadContexts`), and the response each replies to.
    thread_contexts: HashMap<String, Vec<Value>>,
    /// A sidebar drag is over the composer (`data-thread-context-over`).
    thread_drop: bool,
    replies: HashMap<String, Value>,
    /// The skills, models and titles chips were last labeled from.
    chip_catalog_seen: u64,
    /// `@` threads rank by recency as of when the composer mounted, from candidates folded once
    /// per shell change.
    mounted_ms: f64,
    mention_threads: Option<(MentionKey, crate::model::palette::MentionCandidates)>,
    /// Threads whose next message starts a fresh session (`/clear`).
    fresh_sessions: HashSet<String>,
    /// Attachments per route, like the drafts, and their uploads.
    attachments: HashMap<String, Vec<attachments::Attachment>>,
    uploads: HashMap<u64, Task<()>>,
    next_attachment: u64,
    /// SnapShot captures' app icons by attachment.
    snapshot_icons: HashMap<u64, std::sync::Arc<RenderImage>>,
    /// A send waiting for uploads: its route and whether it was the alternate send.
    send_held: Option<(String, bool)>,
    advance_task: Option<Task<()>>,
    /// The composer's laid-out height. A cached view is sized by the style its parent passes,
    /// so `ChatView` reserves this much and re-renders when `on_resize` reports a change.
    pub height: Rc<Cell<Pixels>>,
    pub on_resize: Option<OnResize>,
    send_art: Option<(super::stage::CacheKey, Arc<Image>)>,
    /// The prompt-suggestion stream this composer holds, and its latest item.
    suggestion_stream: suggestion::Subscribed,
    suggestion: Option<Value>,
    /// The `/usage-limits` panel, while open.
    usage_panel: Option<usage_limits::Panel>,
    /// When the connection dropped, a repaint due when shown copy changes, and whether a
    /// usage-limit recovery change is on its way.
    offline_since: Option<i64>,
    /// The environment `offline_since` is about.
    offline_env: Option<crate::environment::EnvId>,
    wake: Option<(i64, Task<()>)>,
    recovery_saving: bool,
    /// The stash menu, its highlighted entry, and how many stashes have pulsed the badge.
    stash_menu: bool,
    stash_highlight: usize,
    stash_pulse: u64,
    /// The sent prompt ArrowUp last recalled.
    history: Option<history::Position>,
    /// The comment editor of a citation chip, while open.
    citation_editor: Option<citation::Editor>,
    /// A skill, model or review comment chip's popover, while open.
    chip_popover: Option<chip_popover::Open>,
    /// The pull request chip under the pointer and its preview card.
    pr_hover: Option<pr_preview::Hover>,
    /// A queued message being edited here (`useQueuedRunEdit`): its run, and the draft it set
    /// aside, which comes back when the edit saves or is cancelled.
    queued_edit: Option<QueuedEdit>,
    pub on_queued_edit: Option<QueuedEditListener>,
    /// A provider-native subagent's bar counts its working time up once a second.
    subagent_tick: Option<Task<()>>,
    /// The bar's width last frame, which decides what it fits (`@container/composer-surface`).
    surface_width: Rc<Cell<Pixels>>,
    /// Dictation into this composer's draft.
    voice: Entity<voice::VoiceField>,
    _subscriptions: Vec<Subscription>,
}

/// Hears a queued edit start or end.
pub type QueuedEditListener = Rc<dyn Fn(&mut App)>;

struct QueuedEdit {
    route_key: String,
    run_id: String,
    saved: String,
}

fn route_key(route: &Route) -> String {
    match route {
        Route::Thread(id) => format!("thread:{id}"),
        Route::Draft { project_id } => format!("draft:{}", project_id.as_deref().unwrap_or("")),
        Route::Settings | Route::Page(_) => "settings".into(),
    }
}

impl ComposerView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        cx.set_global(MainComposer(cx.entity().downgrade()));
        let thread = stores.thread.clone();
        let mut this = Self::build(stores, thread, None, window, cx);
        this.sync_suggestion(cx);
        this
    }

    /// A composer for one thread shown beside the route, such as a side chat in the panel.
    pub fn for_thread(
        thread_id: String,
        thread: Entity<ThreadStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = Stores::get(cx);
        let mut this = Self::build(stores, thread, Some(thread_id), window, cx);
        this.sync_suggestion(cx);
        this
    }

    /// The routed thread's composer, if it is still open.
    pub fn main(cx: &App) -> Option<Entity<ComposerView>> {
        cx.try_global::<MainComposer>()?.0.upgrade()
    }

    fn build(
        stores: Stores,
        thread: Entity<ThreadStore>,
        fixed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // `composer.stash` is bound by `keys` like every command; this reads the stash.
        stash::entries(cx);
        // The composer draws its own placeholder (`render_placeholder`).
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
        });
        let mut subscriptions =
            vec![
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter {
                            shift: false,
                            secondary,
                        } => this.submit(*secondary, window, cx),
                        InputEvent::Change => {
                            this.stash_menu = false;
                            this.reconcile_tokens(tokens::Derive::Inserted, cx);
                            this.sync_menu(cx);
                            cx.notify()
                        }
                        _ => {}
                    }
                }),
                cx.observe(&thread, |this, _, cx| {
                    this.stop_pending &= this.thread.read(cx).detail.active_run().is_some();
                    cx.notify();
                }),
                cx.observe(&stores.config, |this, _, cx| {
                    this.refresh_chips(cx);
                    this.sync_suggestion(cx);
                    cx.notify()
                }),
                cx.observe(&stores.shell, |this, _, cx| {
                    this.refresh_chips(cx);
                    this.track_connection(cx);
                    this.sync_suggestion(cx);
                    cx.notify()
                }),
                cx.observe(&stores.streams, |this, _, cx| this.read_suggestion(cx)),
                // The environments' connections, for the banner about this thread's machine.
                cx.observe(&stores.environments, |this, _, cx| {
                    this.track_connection(cx);
                    cx.notify()
                }),
                cx.observe(&input, |this, _, cx| this.follow_caret(cx)),
                cx.on_release(|this, _| {
                    if let Some((key, _)) = this.suggestion_stream.take() {
                        this.stores.client.unsubscribe(key);
                    }
                }),
            ];
        if fixed.is_none() {
            subscriptions.push(cx.observe_in(&stores.nav, window, |this, _, window, cx| {
                this.sync_route(window, cx)
            }));
        }
        let voice = Self::voice_field(cx.entity().downgrade(), fixed.is_some(), cx);
        subscriptions.push(cx.observe(&voice, |_, _, cx| cx.notify()));
        let route_key = route_key(&match &fixed {
            Some(id) => Route::Thread(id.clone()),
            None => stores.nav.read(cx).view().clone(),
        });
        Self {
            stores,
            thread,
            fixed,
            input,
            drafts: HashMap::new(),
            choices: HashMap::new(),
            route_key,
            sending: false,
            stop_pending: false,
            question_index: 0,
            answers: HashMap::new(),
            question_collapsed: false,
            menu: None,
            dismissed: None,
            menu_scroll: ScrollHandle::new(),
            paths: menu::PathResults::default(),
            path_task: None,
            pull_requests: Default::default(),
            linked_names: Default::default(),
            snapshots: HashMap::new(),
            snapshot_task: None,
            open_model_picker: false,
            open_mode_menu: false,
            background_launch: false,
            remembered: HashMap::new(),
            thread_contexts: HashMap::new(),
            thread_drop: false,
            replies: HashMap::new(),
            citation_editor: None,
            chip_popover: None,
            pr_hover: None,
            chip_catalog_seen: 0,
            mounted_ms: crate::model::timeline::now_ms() as f64,
            mention_threads: None,
            fresh_sessions: HashSet::new(),
            attachments: HashMap::new(),
            uploads: HashMap::new(),
            next_attachment: 0,
            snapshot_icons: HashMap::new(),
            send_held: None,
            advance_task: None,
            height: Rc::new(Cell::new(px(0.))),
            on_resize: None,
            send_art: None,
            suggestion_stream: None,
            suggestion: None,
            usage_panel: None,
            offline_since: None,
            offline_env: None,
            wake: None,
            recovery_saving: false,
            stash_menu: false,
            stash_highlight: 0,
            stash_pulse: 0,
            history: None,
            queued_edit: None,
            on_queued_edit: None,
            subagent_tick: None,
            surface_width: Default::default(),
            voice,
            _subscriptions: subscriptions,
        }
    }

    /// The queued run this composer edits, on the route it was started from.
    pub fn editing_queued_run(&self) -> Option<String> {
        self.queued_edit
            .as_ref()
            .filter(|edit| edit.route_key == self.route_key)
            .map(|edit| edit.run_id.clone())
    }

    /// `queuedRunEditBlockedReason`: an open question holds the composer.
    pub fn queued_edit_blocked(&self, cx: &App) -> Option<&'static str> {
        self.has_question(cx)
            .then_some("Answer the question to edit queued messages")
    }

    /// `beginEdit`: the queued message's text in the composer, the draft set aside.
    pub fn begin_queued_edit(
        &mut self,
        run_id: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.queued_edit_blocked(cx).is_some() {
            return;
        }
        let saved = match self.queued_edit.take() {
            Some(edit) if edit.route_key == self.route_key => edit.saved,
            _ => self.input.read(cx).value().to_string(),
        };
        self.queued_edit = Some(QueuedEdit {
            route_key: self.route_key.clone(),
            run_id,
            saved,
        });
        self.set_prompt(text, window, cx);
        self.focus(window, cx);
        window.dispatch_action(Box::new(gpui_kit::component::input::MoveToEnd), cx);
        self.queued_edit_changed(cx);
    }

    /// `cancelEdit`: the draft set aside comes back.
    pub fn cancel_queued_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.queued_edit.take() else {
            return;
        };
        self.set_prompt(edit.saved, window, cx);
        self.queued_edit_changed(cx);
    }

    fn queued_edit_changed(&self, cx: &mut Context<Self>) {
        // The timeline reads the composer back, so it hears after this update ends.
        if let Some(notify) = self.on_queued_edit.clone() {
            cx.defer(move |cx| notify(cx));
        }
        cx.notify();
    }

    /// `queued-run.edit` with the composer's text; the draft set aside comes back once sent.
    fn save_queued_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.queued_edit.take() else {
            return;
        };
        let Route::Thread(thread_id) = self.route(cx) else {
            return;
        };
        let text = self.input.read(cx).value().trim().to_string();
        if text.is_empty() {
            self.queued_edit = Some(edit);
            return;
        }
        let command = serde_json::json!({
            "type": "queued-run.edit",
            "commandId": crate::client::new_id(),
            "threadId": thread_id,
            "runId": edit.run_id,
            "text": text,
        });
        let reply = self
            .stores
            .client
            .call_with_reply("orchestration.dispatchCommand", command);
        let stores = self.stores.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Err(error)) = reply.recv().await {
                cx.update(|cx| {
                    stores.show_toast(
                        crate::state::Toast::error(t("Could not save the edited queued message."))
                            .error_description(crate::model::vcs::error_message(&error)),
                        cx,
                    )
                });
            }
        })
        .detach();
        self.set_prompt(edit.saved, window, cx);
        self.queued_edit_changed(cx);
    }

    /// `thread.editQueuedMessage`: the newest queued message into the composer.
    fn edit_latest_queued(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing_queued_run().is_some() || self.queued_edit_blocked(cx).is_some() {
            return false;
        }
        let detail = self.thread.read(cx).detail.clone();
        let Some(latest) = detail.queued_runs().last().copied().cloned() else {
            return false;
        };
        let guest = detail
            .items
            .iter()
            .find(|i| i.kind == "user_message" && i.str("messageId") == latest.user_message_id.as_deref())
            .is_some_and(|m| m.raw.pointer("/context/guest").is_some());
        if guest {
            return false;
        }
        let text = detail.queued_text(&latest);
        self.begin_queued_edit(latest.id.clone(), text, window, cx);
        true
    }

    pub fn input(&self) -> Entity<TextareaState> {
        self.input.clone()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |state, cx| state.focus(window, cx));
    }

    fn sync_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = route_key(self.stores.nav.read(cx).view());
        if key == self.route_key {
            return;
        }
        let text = self.input.read(cx).value().to_string();
        self.drafts
            .insert(std::mem::replace(&mut self.route_key, key.clone()), text);
        let next = self.drafts.remove(&key).unwrap_or_default();
        self.set_prompt(next, window, cx);
        self.question_index = 0;
        self.answers.clear();
        self.question_collapsed = false;
        self.close_menu();
        self.dismissed = None;
        self.send_held = None;
        self.sync_suggestion(cx);
        self.focus(window, cx);
        cx.notify();
    }

    /// The folder "@" searches: the thread's worktree, else its project.
    fn cwd(&self, cx: &App) -> Option<String> {
        let shell = &self.stores.shell.read(cx).shell;
        match self.route(cx) {
            Route::Thread(id) => {
                let thread = shell.thread(&id)?;
                thread.worktree_path.clone().or_else(|| {
                    shell
                        .project(&thread.project_id)
                        .map(|p| p.workspace_root.clone())
                })
            }
            _ => self
                .draft_project(cx)
                .and_then(|id| shell.project(&id).map(|p| p.workspace_root.clone())),
        }
    }

    fn menu_action(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let keystroke = Keystroke {
            key: key.into(),
            key_char: None,
            modifiers: Modifiers::default(),
        };
        let taken = self.stash_menu_key(key, Modifiers::default(), window, cx)
            || self.menu_key(&keystroke, window, cx);
        if taken {
            cx.stop_propagation();
        }
        taken
    }

    fn on_key_capture(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.send_held.take().is_some() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.menu_key(&event.keystroke, window, cx)
            || (event.keystroke.key == "backspace"
                && self.stash_menu_key("backspace", event.keystroke.modifiers, window, cx))
        {
            cx.stop_propagation();
        }
    }

    /// Escape: a held send first, then the open menu, then the prompt suggestion.
    fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_held.take().is_some()
            || self.close_chip_popover(cx)
            || self.stash_menu_key("escape", Modifiers::default(), window, cx)
        {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let keystroke = Keystroke {
            key: "escape".into(),
            key_char: None,
            modifiers: Modifiers::default(),
        };
        if self.menu_key(&keystroke, window, cx) || self.dismiss_suggestion(cx) {
            cx.stop_propagation();
        }
    }

    /// Tab: the open menu's pick, else the prompt suggestion into an empty composer.
    fn on_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = Keystroke {
            key: "tab".into(),
            key_char: None,
            modifiers: Modifiers::default(),
        };
        if self.menu_key(&keystroke, window, cx) || self.accept_suggestion(window, cx) {
            cx.stop_propagation();
        }
    }

    /// `activePendingApproval`: the first approval the thread waits on.
    fn approval(&self, cx: &App) -> Option<crate::model::thread::RuntimeRequest> {
        self.thread
            .read(cx)
            .detail
            .pending_requests()
            .into_iter()
            .find(|p| p.request.kind != "user_input")
            .map(|p| p.request.clone())
    }

    /// The thread whose next message starts a fresh session (`freshSessionArmed`).
    fn fresh_session_armed(&self, cx: &App) -> Option<String> {
        let Route::Thread(thread_id) = self.route(cx) else {
            return None;
        };
        (self.fresh_sessions.contains(&thread_id) && self.fresh_session_available(cx))
            .then_some(thread_id)
    }

    /// `projectSelectionRequired`: a new thread with no project to start in.
    fn project_selection_required(&self, cx: &App) -> bool {
        matches!(self.route(cx), Route::Draft { .. }) && self.draft_project(cx).is_none()
    }

    /// `showProviderUnavailable`: the server's providers are known and none can take this
    /// composer's message (a started thread keeps its driver).
    fn provider_unavailable(&self, cx: &App) -> bool {
        let config = &self.stores.view_config(cx).read(cx).config;
        if config.raw.is_null() {
            return false;
        }
        let locked = match self.route(cx) {
            Route::Thread(id) => self
                .stores
                .shell
                .read(cx)
                .shell
                .thread(&id)
                .filter(|t| t.latest_run_id.is_some())
                .and_then(|t| t.provider_instance_id.clone())
                .and_then(|instance| config.provider(&instance).map(|p| p.driver.clone())),
            _ => None,
        };
        !config.providers.iter().any(|p| {
            p.enabled && p.is_available && locked.as_ref().is_none_or(|d| *d == p.driver)
        })
    }

    /// `composerRunsDraftLocally`: a draft the client answers itself (`/side`, `/usage-limits`,
    /// `/clear`), so the send button shows a plain send while a turn runs.
    fn runs_locally(&self, cx: &App) -> bool {
        let prompt = self.input.read(cx).value().to_string();
        if search::parse_side_chat_command(&prompt).is_some() {
            return matches!(self.route(cx), Route::Thread(_));
        }
        let only_text = self.route_attachments().is_empty()
            && self
                .thread_contexts
                .get(&self.route_key)
                .is_none_or(Vec::is_empty)
            && !self.replies.contains_key(&self.route_key);
        only_text
            && ((crate::model::usage_limits::is_command(&prompt) && self.usage_limits_offered(cx))
                || (search::is_clear_command(prompt.trim()) && self.fresh_session_available(cx)))
    }

    /// `/clear`: the thread's next message starts a fresh provider session.
    fn arm_fresh_session(&mut self, cx: &mut Context<Self>) {
        if let Route::Thread(thread_id) = self.route(cx) {
            self.fresh_sessions.insert(thread_id);
            cx.notify();
        }
    }

    fn route(&self, cx: &App) -> Route {
        match &self.fixed {
            Some(id) => Route::Thread(id.clone()),
            None => self.stores.nav.read(cx).view().clone(),
        }
    }

    fn draft_project(&self, cx: &App) -> Option<String> {
        match self.route(cx) {
            Route::Draft { project_id } => project_id.or_else(|| {
                self.stores
                    .shell
                    .read(cx)
                    .shell
                    .default_project()
                    .map(|p| p.id.clone())
            }),
            _ => None,
        }
    }

    /// The model this composer sends with: the draft's pick, else the thread's or project's,
    /// else the server default.
    fn model_selection(&self, cx: &App) -> Option<Value> {
        if let Some(model) = self
            .choices
            .get(&self.route_key)
            .and_then(|c| c.model.clone())
        {
            return Some(model);
        }
        let config = &self.stores.view_config(cx).read(cx).config;
        match self.route(cx) {
            Route::Thread(_) => self
                .thread
                .read(cx)
                .detail
                .model_selection()
                .cloned()
                .or_else(|| config.default_model_selection()),
            _ => {
                let shell = &self.stores.shell.read(cx).shell;
                self.draft_project(cx)
                    .and_then(|id| {
                        shell
                            .project(&id)
                            .and_then(|p| p.default_model_selection.clone())
                    })
                    .filter(|v| !v.is_null())
                    .or_else(|| config.default_model_selection())
            }
        }
    }

    fn runtime_mode(&self, cx: &App) -> String {
        if let Some(mode) = self
            .choices
            .get(&self.route_key)
            .and_then(|c| c.runtime_mode.clone())
        {
            return mode;
        }
        match self.route(cx) {
            Route::Thread(_) => self.thread.read(cx).detail.runtime_mode().to_owned(),
            _ => self.stores.view_config(cx).read(cx).config.default_runtime_mode(),
        }
    }

    fn set_choice(&mut self, f: impl FnOnce(&mut DraftChoice), cx: &mut Context<Self>) {
        f(self.choices.entry(self.route_key.clone()).or_default());
        cx.notify();
    }

    fn clear_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |state, cx| state.set_value("", window, cx));
        // `set_value` drops the undo history a remembered chip could come back through.
        self.remembered.clear();
        self.close_menu();
        self.dismissed = None;
    }

    /// The mode and model a send from here uses (`getSendContext`), which a side chat started
    /// from this thread inherits.
    pub fn send_settings(&self, cx: &App) -> (String, Option<Value>) {
        (self.runtime_mode(cx), self.model_selection(cx))
    }

    /// The model this draft starts on, before anything is picked here.
    pub fn set_model_choice(&mut self, model: Value) {
        self.choices.entry(self.route_key.clone()).or_default().model = Some(model);
    }

    /// `addThreadContexts(parent, [threadContextRecord(thread)], {insertAtCaret: false})`: a
    /// thread chip at the end of the parent's draft, once per thread.
    pub fn add_thread_context(
        &mut self,
        parent_id: &str,
        thread_id: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = route_key(&Route::Thread(parent_id.to_owned()));
        self.add_thread_context_to(key, thread_id, title, window, cx);
    }

    /// `writeHandoffToComposer`: a hand-off's task after the draft's text, once
    /// (`appendHandoff`), and its review comment chips, each placed once at the end. A chip
    /// with the id of one the draft holds takes the newer copy, unless the draft's is the plain
    /// pull request chip (its text is `plain`) and the newer is not: a draft that asks for a
    /// change keeps it.
    pub fn write_handoff(
        &mut self,
        route: &Route,
        prompt: &str,
        records: Vec<(Value, String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = route_key(route);
        let current = if key == self.route_key {
            self.input.read(cx).value().to_string()
        } else {
            self.drafts.get(&key).cloned().unwrap_or_default()
        };
        let mut next = crate::model::pr_review::append_prompt(&current, prompt);
        let contexts = self.thread_contexts.entry(key.clone()).or_default();
        for (record, reference, plain) in records {
            let id = record.get("contextId").cloned();
            match contexts.iter_mut().find(|r| r.get("contextId") == id.as_ref()) {
                Some(existing) => {
                    let is_plain = |r: &Value| {
                        plain.as_deref().is_some_and(|p| r.get("text").and_then(Value::as_str) == Some(p))
                    };
                    if !(is_plain(existing) && !is_plain(&record)) {
                        *existing = record;
                    }
                }
                None => contexts.push(record),
            }
            let context_id = id.as_ref().and_then(Value::as_str).unwrap_or("");
            if !crate::model::prompt::context_ids(&next).iter().any(|c| c == context_id) {
                if !next.is_empty() && !next.ends_with(char::is_whitespace) {
                    next.push(' ');
                }
                next.push_str(&reference);
                next.push(' ');
            }
        }
        if key == self.route_key {
            self.set_prompt(next, window, cx);
            self.focus(window, cx);
        } else {
            self.drafts.insert(key, next);
        }
        cx.notify();
    }

    /// `useThreadContextDrop`: threads dragged out of the sidebar join this draft as chips.
    fn drop_threads(&mut self, thread_ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let titles: Vec<(String, String)> = {
            let shell = &Stores::get(cx).shell.read(cx).shell;
            thread_ids
                .iter()
                .filter_map(|id| Some((id.clone(), shell.thread(id)?.title.clone())))
                .collect()
        };
        for (id, title) in titles {
            self.add_thread_context_to(self.route_key.clone(), &id, &title, window, cx);
        }
    }

    /// Follows a sidebar drag over the composer, which lights up while it would take the drop.
    fn accept_thread_drops(&self, root: Div, cx: &mut Context<Self>) -> Div {
        use super::sidebar::ThreadDrag;
        root.on_drag_move::<ThreadDrag>(cx.listener(
            |this, event: &DragMoveEvent<ThreadDrag>, _, cx| {
                let over = event.bounds.contains(&event.event.position);
                if this.thread_drop != over {
                    this.thread_drop = over;
                    cx.notify();
                }
            },
        ))
        .on_drop(cx.listener(|this, drag: &ThreadDrag, window, cx| {
            this.thread_drop = false;
            this.drop_threads(&drag.threads, window, cx);
            cx.notify();
        }))
    }

    fn add_thread_context_to(
        &mut self,
        key: String,
        thread_id: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let record = crate::model::prompt::thread_record(&self.environment_id(cx), thread_id, title);
        let Some((context_id, kind, label)) = crate::model::prompt::record_reference(&record)
        else {
            return;
        };
        let records = self.thread_contexts.entry(key.clone()).or_default();
        if records
            .iter()
            .any(|r| r.get("contextId").and_then(Value::as_str) == Some(context_id.as_str()))
        {
            return;
        }
        records.push(record);
        let reference = crate::model::prompt::context_reference(&kind, &context_id, &label);
        if key == self.route_key {
            let prompt = self.input.read(cx).value().to_string();
            if !crate::model::prompt::context_ids(&prompt).contains(&context_id) {
                self.insert_at_end(&format!("{reference} "), window, cx);
            }
        } else {
            let draft = self.drafts.entry(key).or_default();
            if !crate::model::prompt::context_ids(draft).contains(&context_id) {
                if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
                    draft.push(' ');
                }
                draft.push_str(&reference);
                draft.push(' ');
            }
        }
        cx.notify();
    }

    /// After "Edit from here": the message's text after anything typed since, with the thread
    /// records its chips need, and the caret at the end.
    pub fn recall(
        &mut self,
        prompt: String,
        records: Vec<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.input.read(cx).value().to_string();
        let next = if prompt.is_empty() {
            current
        } else if current.is_empty() {
            prompt
        } else {
            format!("{current}\n\n{prompt}")
        };
        let contexts = self.thread_contexts.entry(self.route_key.clone()).or_default();
        for record in records {
            let id = record.get("contextId").cloned();
            if !contexts.iter().any(|r| r.get("contextId") == id.as_ref()) {
                contexts.push(record);
            }
        }
        self.set_prompt(next, window, cx);
        self.focus(window, cx);
        cx.notify();
    }

    /// `sideChatDisabledReason` for this composer's thread.
    fn side_chat_disabled_reason(&self, cx: &App) -> Option<&'static str> {
        let thread_id = match self.route(cx) {
            Route::Thread(id) => Some(id),
            _ => None,
        };
        super::right_panel::side_chat::disabled_reason(&self.stores, thread_id.as_deref(), cx)
    }

    /// `/side <text>` and `/btw <text>`: the text, its attachments and context start a side
    /// chat; the draft clears at once and comes back if the side chat does not start.
    fn send_side_chat(&mut self, side_prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        let Route::Thread(parent_id) = self.route(cx) else {
            return;
        };
        let reply = self.replies.get(&self.route_key).cloned();
        let text = crate::model::prompt::with_reply_reference(&side_prompt, reply.as_ref())
            .trim()
            .to_string();
        let mut records = self.referenced_thread_records(&text);
        records.extend(reply);
        let attachments = match self.outgoing_attachments() {
            attachments::Outgoing::Ready(records) => records,
            attachments::Outgoing::Uploading => {
                self.send_held = Some((self.route_key.clone(), false));
                cx.notify();
                return;
            }
            attachments::Outgoing::Failed(error) => {
                self.stores.notify_error(error, cx);
                return;
            }
        };
        let has_content = !text.is_empty() || !attachments.is_empty() || !records.is_empty();
        let (mode, model) = self.send_settings(cx);
        let prompt_at_send = self.input.read(cx).value().to_string();
        let key = self.route_key.clone();
        let contexts = self.thread_contexts.get(&key).cloned();
        let staged_reply = self.replies.get(&key).cloned();
        let message = has_content.then(|| super::right_panel::side_chat::Message {
            title_seed: commands::title_seed(&text, &attachments),
            context: crate::model::prompt::message_context(records),
            attachments,
            text,
        });
        let staged = if has_content {
            let staged = self.take_attachments(window, cx);
            self.clear_draft_context();
            self.clear_input(window, cx);
            Some(staged)
        } else {
            None
        };
        let task = super::right_panel::side_chat::start(&self.stores, &parent_id, message, mode, model, cx);
        cx.spawn_in(window, async move |this, cx| {
            let started = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if started {
                    if staged.is_none() && this.route_key == key {
                        this.clear_input(window, cx);
                    }
                    return;
                }
                let Some(staged) = staged else { return };
                // `restoreComposerDraft`: nothing typed or attached is lost.
                this.restore_attachments(key.clone(), staged);
                if let Some(contexts) = contexts {
                    this.thread_contexts.insert(key.clone(), contexts);
                }
                if let Some(reply) = staged_reply {
                    this.replies.insert(key.clone(), reply);
                }
                if this.route_key == key {
                    this.set_prompt(prompt_at_send, window, cx);
                } else {
                    this.drafts.insert(key, prompt_at_send);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Enter sends; Cmd/Ctrl+Enter flips steer and queue while a run works.
    fn submit(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.submit_after_dictation(secondary, window, cx) {
            return;
        }
        let prompt = self.input.read(cx).value().to_string();
        // `/usage-limits` opens the panel instead of reaching the agent.
        if !self.has_question(cx)
            && crate::model::usage_limits::is_command(&prompt)
            && self.usage_limits_offered(cx)
        {
            if self.open_usage_limits(cx) {
                self.clear_input(window, cx);
            }
            return;
        }
        // `/side` beats an open question, unless side chats cannot start here.
        let side_prompt = search::parse_side_chat_command(&prompt);
        let side_reason = side_prompt
            .as_ref()
            .and_then(|_| self.side_chat_disabled_reason(cx));
        let starts_side_chat = side_prompt.is_some() && side_reason.is_none();
        if self.has_question(cx) && !starts_side_chat {
            self.submit_answers(window, cx);
            return;
        }
        if self.editing_queued_run().is_some() {
            self.save_queued_edit(window, cx);
            return;
        }
        let typed = prompt.trim().to_string();
        let attached = !self.route_attachments().is_empty();
        // An empty draft has nothing to send; Enter does what Resume thread does.
        if typed.is_empty() && !attached && !self.sending && self.resume(cx).is_some() {
            self.resume_thread(cx);
            return;
        }
        if (typed.is_empty() && !attached) || self.sending {
            return;
        }
        let reply = self.replies.get(&self.route_key).cloned();
        // `snapshotComposerSend`: the reply leads the text, then the whole is trimmed.
        let text = crate::model::prompt::with_reply_reference(&prompt, reply.as_ref())
            .trim()
            .to_string();
        let mut records = self.referenced_thread_records(&text);
        let holds_only_text = !attached && records.is_empty() && reply.is_none();
        records.extend(reply);
        let context = crate::model::prompt::message_context(records);
        let route = self.route(cx);
        if let Route::Thread(thread_id) = &route
            && holds_only_text
            && search::is_clear_command(&text)
            && self.fresh_session_available(cx)
        {
            self.fresh_sessions.insert(thread_id.clone());
            self.clear_input(window, cx);
            cx.notify();
            return;
        }
        if let Some(side_prompt) = side_prompt {
            match side_reason {
                Some(reason) => self.stores.toast(
                    crate::state::ToastKind::Warning,
                    t("Side chat not started"),
                    Some(reason.into()),
                    Some(5),
                    cx,
                ),
                None => self.send_side_chat(side_prompt, window, cx),
            }
            return;
        }
        let attachments = match self.outgoing_attachments() {
            attachments::Outgoing::Ready(records) => records,
            attachments::Outgoing::Uploading => {
                self.send_held = Some((self.route_key.clone(), secondary));
                cx.notify();
                return;
            }
            attachments::Outgoing::Failed(error) => {
                self.stores.notify_error(error, cx);
                return;
            }
        };
        match route {
            Route::Thread(thread_id) => {
                self.send_to_thread(&thread_id, text, attachments, context, secondary, window, cx)
            }
            Route::Draft { .. } => self.launch(text, attachments, context, window, cx),
            Route::Settings | Route::Page(_) => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn send_to_thread(
        &mut self,
        thread_id: &str,
        text: String,
        attachments: Vec<Value>,
        context: Option<Value>,
        flip: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stores = self.stores.clone();
        let thread = self.thread.clone();
        let detail = &thread.read(cx).detail;
        let approvals: Vec<crate::model::thread::RuntimeRequest> = detail
            .pending_requests()
            .into_iter()
            .filter(|p| p.request.kind != "user_input")
            .map(|p| p.request.clone())
            .collect();
        // The first approval that takes feedback gets the text as its decline reason, and no
        // message goes out (`sendApprovalFeedback`).
        if let Some(first) = approvals
            .first()
            .filter(|a| a.supports_feedback() && a.is_live())
        {
            if !attachments.is_empty() || context.is_some() {
                stores.notify_error(t("Send approval feedback without attachments or added context."), cx);
                return;
            }
            stores.dispatch(commands::decline_with_feedback(thread_id, &first.id, text.trim()));
            self.clear_draft_context();
            self.clear_input(window, cx);
            return;
        }
        let fresh = self.fresh_session_available(cx) && self.fresh_sessions.remove(thread_id);
        // Otherwise a message redirects the agent: every approval it replaces is declined first
        // (`declinePendingApprovals`), and the message steers the waiting turn.
        for approval in approvals.iter().filter(|a| a.is_live()) {
            stores.dispatch(commands::respond_approval(thread_id, &approval.id, "decline"));
        }
        let working = detail.active_run().is_some();
        let mode = if !working {
            DispatchMode::Auto
        } else {
            let steer_default = !approvals.is_empty() || stores.prefs.read(cx).prefs.steers();
            if steer_default != flip {
                DispatchMode::Steer
            } else {
                DispatchMode::Queue
            }
        };
        let choice = self.choices.remove(&self.route_key).unwrap_or_default();
        if let Some(mode) = choice.runtime_mode.filter(|m| m != detail.runtime_mode()) {
            stores.dispatch(commands::set_runtime_mode(thread_id, &mode));
        }
        let current_instance = detail
            .model_selection()
            .and_then(|m| m.get("instanceId"))
            .cloned();
        let mut with_message = None;
        if let Some(model) = choice.model.filter(|m| Some(m) != detail.model_selection()) {
            if model.get("instanceId").cloned() == current_instance {
                stores.dispatch(commands::set_model(thread_id, &model));
            } else {
                with_message = Some(model);
            }
        }
        let mut command = commands::send_message(
            thread_id,
            &text,
            &attachments,
            mode,
            with_message.as_ref(),
            fresh,
        );
        if let Some(context) = context {
            command["context"] = context;
        }
        stores.dispatch(command);
        self.take_attachments(window, cx);
        self.clear_draft_context();
        self.clear_input(window, cx);
        self.usage_panel = None;
    }

    /// `clearComposerDraftContent` for what rides beside the text: thread records and the reply.
    fn clear_draft_context(&mut self) {
        self.thread_contexts.remove(&self.route_key);
        self.replies.remove(&self.route_key);
    }

    /// A send that creates a worktree first asks to run the project's own worktree commands
    /// when nobody approved their text yet (`ensureWorktreeLayoutApproved`); the draft is
    /// compared across the wait like any other.
    fn launch(
        &mut self,
        text: String,
        attachments: Vec<Value>,
        context: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.draft_project(cx) else {
            return self.launch_now(text, attachments, context, window, cx);
        };
        let worktree = super::details::workspace::draft_strategy(&self.stores, &project_id, cx)
            .is_ok_and(|strategy| strategy.get("type").and_then(Value::as_str) == Some("worktree"));
        if !worktree {
            return self.launch_now(text, attachments, context, window, cx);
        }
        let title = self
            .stores
            .shell
            .read(cx)
            .shell
            .project(&project_id)
            .map(|p| p.title.clone())
            .unwrap_or_default();
        let before = self.input.read(cx).value().to_string();
        self.sending = true;
        cx.notify();
        let view = cx.entity().downgrade();
        super::worktree_approval::ensure_approved(
            &self.stores.clone(),
            &project_id,
            &title,
            window,
            cx,
            move |outcome, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.sending = false;
                    match outcome {
                        super::worktree_approval::Outcome::Proceed => {
                            if this.input.read(cx).value().as_ref() != before {
                                this.stores.notify_error(
                                    t("Draft changed while preparing this message. Review it and send again."),
                                    cx,
                                );
                            } else {
                                this.launch_now(text, attachments, context, window, cx);
                            }
                        }
                        super::worktree_approval::Outcome::Cancelled => {}
                        super::worktree_approval::Outcome::Blocked(message) => {
                            this.stores.notify_error(message, cx)
                        }
                    }
                    cx.notify();
                });
            },
        );
    }

    fn launch_now(
        &mut self,
        text: String,
        attachments: Vec<Value>,
        context: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.draft_project(cx) else {
            self.stores
                .notify_error(t("Add a project to start your first thread."), cx);
            return;
        };
        let Some(model) = self.model_selection(cx) else {
            self.stores
                .notify_error(t("No provider available"), cx);
            return;
        };
        let runtime_mode = self.runtime_mode(cx);
        let strategy = match super::details::workspace::draft_strategy(&self.stores, &project_id, cx) {
            Ok(strategy) => strategy,
            Err(error) => {
                self.stores.notify_error(t(error), cx);
                return;
            }
        };
        let mut input = commands::launch_thread(
            &project_id,
            &text,
            &attachments,
            &model,
            &runtime_mode,
            strategy,
        );
        if let Some(context) = context {
            input["initialMessage"]["context"] = context;
        }
        let thread_id = input["threadId"].as_str().unwrap_or_default().to_owned();
        let reply = self
            .stores
            .client
            .call_with_reply("orchestration.launchThread", input);
        let background = self.background_launch;
        self.sending = true;
        let staged = self.take_attachments(window, cx);
        self.clear_input(window, cx);
        let key = self.route_key.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending = false;
                match result {
                    Ok(Ok(value)) => {
                        this.choices.remove(&key);
                        this.thread_contexts.remove(&key);
                        super::details::workspace::clear_draft(&project_id, cx);
                        let id = value
                            .get("threadId")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or(thread_id);
                        if background {
                            // `Started in background`: the draft stays for the next thread.
                            let stores = this.stores.clone();
                            let toast = crate::state::Toast::success(t("Started in background"))
                                .timeout(std::time::Duration::from_secs(5))
                                .action(t_ctx("Open", "verb, opens the background thread"), move |_, _, cx| {
                                    stores.navigate(Route::Thread(id.clone()), cx)
                                });
                            this.stores.show_toast(toast, cx);
                        } else {
                            this.stores.navigate(Route::Thread(id), cx);
                        }
                    }
                    other => {
                        let message = match other {
                            Ok(Err(error)) => error,
                            _ => t("Failed to send message."),
                        };
                        // Give the draft back so nothing typed or attached is lost.
                        this.set_prompt(text.clone(), window, cx);
                        this.restore_attachments(key.clone(), staged);
                        this.stores.show_toast(
                            crate::state::Toast::error(t("Could not start thread"))
                                .error_description(message),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let Route::Thread(thread_id) = self.route(cx) else {
            return;
        };
        let detail = &self.thread.read(cx).detail;
        let run = detail.active_run().map(|r| r.id.clone());
        let thread_stop = self.stores.view_config(cx).read(cx).config.capability("threadStop");
        self.stores
            .dispatch(commands::stop(&thread_id, run.as_deref(), thread_stop));
        self.stop_pending = true;
        cx.notify();
    }

    /// `thread.stop`: interrupts the running turn; `false` when nothing runs.
    pub fn stop_turn(&mut self, cx: &mut Context<Self>) -> bool {
        let running = matches!(self.route(cx), Route::Thread(_))
            && self.thread.read(cx).detail.active_run().is_some();
        if running && !self.stop_pending {
            self.stop(cx);
        }
        running
    }

    /// `thread.steerQueuedMessage`: sends the first queued message into the running turn.
    pub fn steer_first_queued(&self, cx: &App) -> bool {
        let Route::Thread(thread_id) = self.route(cx) else {
            return false;
        };
        let detail = &self.thread.read(cx).detail;
        let (Some(target), Some(first)) = (detail.active_run(), detail.queued_runs().first().copied())
        else {
            return false;
        };
        self.stores
            .dispatch(commands::promote_queued(&thread_id, &first.id, &target.id));
        true
    }

    /// `modelPicker.toggle` from outside the picker: it opens on the next render.
    pub fn open_model_picker(&mut self, cx: &mut Context<Self>) {
        self.open_model_picker = true;
        cx.notify();
    }

    /// `composer.mode`: the permissions menu opens on the next render.
    pub fn open_mode_menu(&mut self, cx: &mut Context<Self>) {
        self.open_mode_menu = true;
        cx.notify();
    }

    /// The composer editor's key context: `composerFocus` and the flags it alone knows.
    fn key_context(&self, cx: &App) -> KeyContext {
        let mut context = KeyContext::default();
        context.add("composerFocus");
        let prompt = self.input.read(cx).value();
        if prompt.trim().is_empty() && self.route_attachments().is_empty() && !self.has_question(cx) {
            context.add("composerEmpty");
        }
        let send = super::settings::client_value(&self.stores.prefs.read(cx).prefs, "sendShortcut");
        if super::keys::composer_requires_modifier(send.as_str(), &prompt) {
            context.add("composerRequiresModifier");
        }
        context
    }

    /// `composerSubmissionIntentForKey`'s alternate and background sends.
    fn key_handlers(&self, editor: Div, cx: &mut Context<Self>) -> Div {
        use super::keys::{EditQueuedMessage, SendAlternate, SendAndNewThread, SendBackground};
        editor
            .on_action(cx.listener(|this, _: &SendAlternate, window, cx| {
                let running = matches!(this.route(cx), Route::Thread(_))
                    && this.thread.read(cx).detail.active_run().is_some();
                if running {
                    this.submit(true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SendBackground, window, cx| {
                if matches!(this.route(cx), Route::Draft { .. }) {
                    this.background_launch = true;
                    this.submit(false, window, cx);
                    this.background_launch = false;
                }
            }))
            .on_action(cx.listener(|this, _: &SendAndNewThread, window, cx| {
                let Route::Thread(thread_id) = this.route(cx) else {
                    return;
                };
                let project_id = this
                    .stores
                    .shell
                    .read(cx)
                    .shell
                    .thread(&thread_id)
                    .map(|t| t.project_id.clone());
                let typed = !this.input.read(cx).value().trim().is_empty();
                this.submit(false, window, cx);
                if typed && this.input.read(cx).value().trim().is_empty() {
                    this.stores.navigate(Route::Draft { project_id }, cx);
                }
            }))
            // Leave the key to caret navigation when there is nothing to edit.
            .on_action(cx.listener(|this, _: &EditQueuedMessage, window, cx| {
                if !this.edit_latest_queued(window, cx) {
                    cx.propagate();
                }
            }))
    }

    fn has_question(&self, cx: &App) -> bool {
        self.thread
            .read(cx)
            .detail
            .pending_requests()
            .iter()
            .any(|p| p.request.kind == "user_input" && p.item.is_some())
    }

    fn question_state(&self, cx: &App) -> Option<(String, Vec<Value>, bool)> {
        let detail = &self.thread.read(cx).detail;
        let pending = detail.pending_requests();
        let question = pending
            .into_iter()
            .find(|p| p.request.kind == "user_input")?;
        let questions = question
            .item?
            .raw
            .get("questions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let dismissable = question
            .request
            .raw
            .pointer("/responseCapability/type")
            .and_then(Value::as_str)
            == Some("message");
        Some((question.request.id.clone(), questions, dismissable))
    }

    fn toggle_answer(&mut self, question: &Value, value: String, cx: &mut Context<Self>) {
        let id = question
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let multi = question.get("multiSelect").and_then(Value::as_bool) == Some(true);
        let answers = self.answers.entry(id).or_default();
        if multi {
            if let Some(index) = answers.iter().position(|a| *a == value) {
                answers.remove(index);
            } else {
                answers.push(value);
            }
        } else {
            *answers = vec![value];
        }
        cx.notify();
    }

    /// `handleOptionSelection`: a single-select pick advances after 200ms, to the next question
    /// or, on the last one, by submitting.
    fn choose_option(
        &mut self,
        question: &Value,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_answer(question, value, cx);
        if question.get("multiSelect").and_then(Value::as_bool) == Some(true) {
            return;
        }
        self.advance_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.submit_answers(window, cx));
        }));
    }

    /// Whether the current question has an answer, chosen or typed.
    fn question_answered(&self, cx: &App) -> bool {
        let Some((_, questions, _)) = self.question_state(cx) else {
            return false;
        };
        let typed = !self.input.read(cx).value().trim().is_empty();
        typed
            || questions
                .get(self.question_index)
                .and_then(|q| q.get("id").and_then(Value::as_str))
                .and_then(|id| self.answers.get(id))
                .is_some_and(|chosen| !chosen.is_empty())
    }

    /// `pendingUserInput.ts`: option answers use `value ?? label`; typed text answers the current
    /// question when it allows a custom answer.
    fn submit_answers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Route::Thread(thread_id) = self.route(cx) else {
            return;
        };
        let Some((request_id, questions, _)) = self.question_state(cx) else {
            return;
        };
        let typed = self.input.read(cx).value().trim().to_string();
        if let Some(current) = questions.get(self.question_index)
            && !typed.is_empty()
        {
            let id = current
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            self.answers.insert(id, vec![typed]);
            self.clear_input(window, cx);
        }
        if self.question_index + 1 < questions.len() {
            self.question_index += 1;
            cx.notify();
            return;
        }
        let mut answers = serde_json::Map::new();
        for question in &questions {
            let id = question
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let multi = question.get("multiSelect").and_then(Value::as_bool) == Some(true);
            let chosen = self.answers.get(&id).cloned().unwrap_or_default();
            answers.insert(
                id,
                if multi {
                    json!(chosen)
                } else {
                    json!(chosen.first().cloned().unwrap_or_default())
                },
            );
        }
        self.stores.dispatch(commands::respond_answers(
            &thread_id,
            &request_id,
            Value::Object(answers),
        ));
        self.answers.clear();
        self.question_index = 0;
        cx.notify();
    }

    /// `joined`: notices sit above it, so its top continues theirs.
    fn render_question(&self, joined: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (request_id, questions, dismissable) = self.question_state(cx)?;
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let question = questions
            .get(self.question_index.min(questions.len().saturating_sub(1)))?
            .clone();
        let qid = question
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let header = question
            .get("header")
            .and_then(Value::as_str)
            .unwrap_or("Question")
            .to_owned();
        let text = question
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let multi = question.get("multiSelect").and_then(Value::as_bool) == Some(true);
        let chosen = self.answers.get(&qid).cloned().unwrap_or_default();
        // `ComposerPendingUserInputPanel`: rows span the header's width (`-ms-1.5`), so radios
        // line up with the question text and the number column sits under the dismiss button.
        let mut options = v_flex().mt_1p5().ml(px(-6.));
        let muted_hover = theme.muted.opacity(0.3);
        for (index, option) in question
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            let label = option
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let value = option
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or(&label)
                .to_owned();
            let description = option
                .get("description")
                .and_then(Value::as_str)
                .filter(|d| *d != label)
                .unwrap_or("")
                .to_owned();
            let selected = chosen.contains(&value);
            let q = question.clone();
            let mark = if multi {
                checkbox_mark(selected, cx)
            } else {
                option_radio(selected, cx)
            };
            options = options.child(
                h_flex()
                    .id(SharedString::from(format!("option-{index}")))
                    .w_full()
                    .items_start()
                    .gap_2p5()
                    .py_1p5()
                    .pl_1p5()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_color(if selected {
                        theme.foreground
                    } else {
                        theme.foreground.opacity(0.7)
                    })
                    .when(!selected, |o| o.hover(move |o| o.bg(muted_hover)))
                    .child(h_flex().h_5().flex_none().child(mark))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(label))
                            .when(!description.is_empty(), |v| {
                                v.child(
                                    div()
                                        .tw_2xs()
                                        .text_color(extra.secondary_label)
                                        .child(description),
                                )
                            }),
                    )
                    .when(index < 9, |o| {
                        o.child(
                            h_flex()
                                .h_5()
                                .w_6()
                                .flex_none()
                                .justify_center()
                                .child(super::widgets::kbd((index + 1).to_string(), cx)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_option(&q, value.clone(), window, cx)
                    })),
            );
        }
        let stores = self.stores.clone();
        let route = self.route(cx);
        let collapsed = self.question_collapsed;
        let header_label = header.clone();
        let header_row = h_flex()
            .id("question-toggle")
            .w_full()
            .min_h_6()
            .px_4()
            .py_1p5()
            .gap_1()
            .rounded(px(12.))
            .cursor_pointer()
            .hover(|r| r.bg(gpui_kit::black().opacity(0.05)))
            .tooltip(tip(if collapsed {
                t("Show the question and its options")
            } else {
                t("Hide the question and its options")
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.question_collapsed = !this.question_collapsed;
                cx.notify();
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .pl_1p5()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .text_color(theme.muted_foreground)
                            .when(collapsed, |d| d.max_w(relative(0.5)).truncate())
                            .child(header_label),
                    )
                    .when(collapsed, |h| {
                        h.child(
                            div()
                                .flex_none()
                                .text_color(theme.muted_foreground.opacity(0.4))
                                .child("·"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(extra.secondary_label)
                                .child(text.clone()),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .when(questions.len() > 1, |h| {
                        h.child(
                            div()
                                .px_1()
                                .text_color(theme.muted_foreground)
                                .child(format!("{}/{}", self.question_index + 1, questions.len())),
                        )
                    })
                    .child(
                        h_flex()
                            .size_6()
                            .justify_center()
                            .child(
                                lucide(if collapsed {
                                    Lucide::ChevronUp
                                } else {
                                    Lucide::ChevronDown
                                })
                                .size(px(14.))
                                .text_color(theme.muted_foreground),
                            ),
                    )
                    .when(dismissable, |h| {
                        h.child(
                            icon_button("question-dismiss", Lucide::X, 24., 14., cx)
                                .tooltip(tip(t("Dismiss question without answering")))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    if let Route::Thread(thread_id) = &route {
                                        stores.dispatch(commands::dismiss_question(
                                            thread_id,
                                            &request_id,
                                        ));
                                    }
                                }),
                        )
                    }),
            );
        let panel = attached_banner(joined, cx).child(header_row).when(!collapsed, |p| {
            p.child(
                v_flex()
                    .pl(px(22.))
                    .pr_4()
                    .pb_1()
                    .child(
                        div()
                            .pt_0p5()
                            .tw_sm()
                            .line_height(relative(1.625))
                            .text_color(theme.foreground.opacity(0.85))
                            .child(text),
                    )
                    .child(options),
            )
        });
        Some(panel.into_any_element())
    }

    fn render_model_picker(&self, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let model = cx.entity().downgrade();
        let mode = cx.entity().downgrade();
        model_picker::ModelPicker::new(
            self.model_selection(cx),
            self.runtime_mode(cx),
            move |pick, _, cx| {
                let _ = model.update(cx, |this, cx| this.set_choice(|c| c.model = Some(pick), cx));
            },
            move |id, _, cx| {
                let _ = mode.update(cx, |this, cx| {
                    this.set_choice(|c| c.runtime_mode = Some(id), cx)
                });
            },
        )
        .open_now(open)
        .into_any_element()
    }

    fn stage_art(&mut self, cx: &App) -> Option<Arc<Image>> {
        let version = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/environment/serverVersion")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let (key, art) = super::stage::current(version.as_deref(), cx)?;
        if let Some((cached, image)) = &self.send_art
            && *cached == key
        {
            return Some(image.clone());
        }
        let image = super::stage::button_image(key.0, &art);
        self.send_art = Some((key, image.clone()));
        Some(image)
    }

    fn render_runtime_mode(&self, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        model_picker::PermissionsMenu::new(
            self.model_selection(cx),
            self.runtime_mode(cx),
            context_chip_base("runtime-mode", cx),
            move |id, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.set_choice(|c| c.runtime_mode = Some(id), cx)
                });
            },
        )
        .open_now(open)
        .into_any_element()
    }

    /// `StopGenerationButton`: 32px, or 28px beside a question's pill; faded while stopping.
    fn render_stop(&self, small: bool, cx: &mut Context<Self>) -> AnyElement {
        let destructive = cx.theme().danger;
        let size = if small { 28. } else { 32. };
        // `disabled:opacity-64` fades the button as one layer; precompose so the square stays
        // white over a faded fill.
        let surface = cx.theme().background.blend(theme::extra(cx).composer);
        let fill = if self.stop_pending {
            surface.blend(destructive.opacity(0.9 * 0.64))
        } else {
            destructive.opacity(0.9)
        };
        let glyph = if self.stop_pending {
            fill.blend(white().opacity(0.64))
        } else {
            white()
        };
        div()
            .id("stop")
            .flex_none()
            .size(px(size))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(fill)
            .when(!self.stop_pending, |b| {
                b.cursor_pointer()
                    .shadow_xs()
                    .hover(move |b| b.bg(destructive))
            })
            .tooltip(tip(if self.stop_pending {
                t("Stopping…")
            } else {
                t_ctx("Interrupt", "verb, stops the running agent")
            }))
            .child(div().size(px(8.)).rounded(px(1.5)).bg(glyph))
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.stop_pending {
                    this.stop(cx)
                }
            }))
            .into_any_element()
    }

    /// `ComposerPrimaryActions` with the dictation button (`children`) in its place before the
    /// main action.
    fn render_primary(&mut self, mic: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let voice_active = self.voice.read(cx).blocks_submission(cx);
        let voice_preparing = self.voice.read(cx).preparing(cx);
        let empty = self.input.read(cx).value().trim().is_empty()
            && self.route_attachments().is_empty()
            && !voice_active;
        let route = self.route(cx);
        let working = matches!(route, Route::Thread(_))
            && self.thread.read(cx).detail.active_run().is_some();
        let held = self
            .send_held
            .as_ref()
            .is_some_and(|(key, _)| *key == self.route_key);
        if self.has_question(cx) {
            // `messageActionPillClassName` at the compact size: "Next" until the last question.
            let questions = self.question_state(cx).map(|(_, q, _)| q.len()).unwrap_or(0);
            let last = self.question_index + 1 >= questions;
            let label = if self.sending {
                t("Submitting...")
            } else if last {
                t_ctx("Submit", "verb, submits answers")
            } else {
                t_ctx("Next", "button that goes to the next question")
            };
            let enabled = !self.sending && !voice_preparing && (voice_active || self.question_answered(cx));
            let hover = theme.background.blend(theme.primary.opacity(0.9));
            // `disabled:opacity-64` fades the pill as one layer; GPUI fades each primitive, which
            // would tint the label with the fill, so the faded fill is precomposed instead.
            let surface = theme.background.blend(theme::extra(cx).composer);
            let fill = if enabled {
                theme.primary
            } else {
                surface.blend(theme.primary.opacity(0.64))
            };
            let label_color = if enabled {
                theme.primary_foreground
            } else {
                surface.blend(theme.primary_foreground.opacity(0.64))
            };
            // `Button size="icon-sm" variant="outline"`: the compact Previous.
            let previous = (self.question_index > 0).then(|| {
                let accent = theme.accent.opacity(0.5);
                let responding = self.sending;
                div()
                    .id("previous-question")
                    .flex_none()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.input)
                    .bg(theme.popover)
                    .when(responding, |b| b.opacity(0.64))
                    .when(!responding, |b| {
                        b.cursor_pointer()
                            .shadow_xs()
                            .hover(move |b| b.bg(accent))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.question_index = this.question_index.saturating_sub(1);
                                cx.notify();
                            }))
                    })
                    .child(
                        lucide(Lucide::ChevronLeft)
                            .size(px(14.))
                            .text_color(theme.foreground),
                    )
            });
            let pill = div()
                .id("submit-answers")
                .h(px(28.))
                .px_3()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(fill)
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(label_color)
                .when(enabled, |b| {
                    b.cursor_pointer()
                        .shadow_xs()
                        .hover(move |b| b.bg(hover))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if !this.submit_after_dictation(false, window, cx) {
                                this.submit_answers(window, cx)
                            }
                        }))
                })
                .child(label);
            return h_flex()
                .flex_none()
                .gap(px(6.))
                .children(previous)
                .child(mic)
                .child(pill)
                .when(working, |h| h.child(self.render_stop(true, cx)))
                .into_any_element();
        }
        if working && empty && !held {
            return h_flex()
                .flex_none()
                .gap_2()
                .child(mic)
                .child(self.render_stop(false, cx))
                .into_any_element();
        }
        let busy = self.sending || held;
        let resume = !busy && self.resume(cx).is_some();
        let disabled = (empty && !resume) || busy || voice_preparing;
        let running = working && !self.runs_locally(cx);
        // A send that declines shown approvals redirects the turn, so it steers.
        let steer_default = self.approval(cx).is_some() || self.stores.prefs.read(cx).prefs.steers();
        let editing = self.editing_queued_run().is_some();
        let (icon, label) = if editing {
            (Lucide::Check, t("Update queued message"))
        } else if !running {
            (Lucide::ArrowUp, t("Submit message"))
        } else if steer_default {
            (Lucide::CornerUpRight, t("Steer message"))
        } else {
            (Lucide::ListPlus, t("Queue message"))
        };
        let tooltip: SharedString = if voice_preparing {
            t("Preparing voice input").into()
        } else if resume {
            t("Resume thread").into()
        } else if held {
            t("Sending when ready").into()
        } else if self.sending {
            t("Submitting message").into()
        } else if running && !editing {
            // `dispatchTooltip`: the click, the modifier-click and `composer.sendAlternate`.
            let modifier = if super::keys::MAC { "⌘" } else { "Ctrl" };
            let send =
                super::settings::client_value(&self.stores.prefs.read(cx).prefs, "sendShortcut");
            let prompt = self.input.read(cx).value();
            let context = super::keys::context()
                .set("composerFocus", true)
                .set("draftThreadRoute", false)
                .set("turnRunning", true)
                .set(
                    "composerRequiresModifier",
                    super::keys::composer_requires_modifier(send.as_str(), &prompt),
                );
            let alternate = super::keys::label_in("composer.sendAlternate", context, cx);
            let modifier = ("modifier", modifier);
            match (alternate, steer_default) {
                (Some(shortcut), true) => t_with(
                    "Click to steer, {modifier}-click or {shortcut} to queue",
                    &[modifier, ("shortcut", &shortcut)],
                ),
                (Some(shortcut), false) => t_with(
                    "Click to queue, {modifier}-click or {shortcut} to steer",
                    &[modifier, ("shortcut", &shortcut)],
                ),
                (None, true) => t_with("Click to steer, {modifier}-click to queue", &[modifier]),
                (None, false) => t_with("Click to queue, {modifier}-click to steer", &[modifier]),
            }
            .into()
        } else {
            label.into()
        };
        // `ComposerPrimaryActions`: on a dev or nightly build the button wears the stage art and
        // fades to 64% when disabled; otherwise `bg-message-action`, greyed when disabled.
        let art = self.stage_art(cx);
        let (fill, glyph) = match (&art, disabled) {
            (Some(_), _) => (None, white()),
            (None, false) => (Some(theme.primary), theme.primary_foreground),
            (None, true) => (Some(theme.foreground.opacity(0.12)), theme.muted_foreground),
        };
        let arrow = icon == Lucide::ArrowUp;
        let send = div()
            .id("send")
            .relative()
            .flex_none()
            .size(px(32.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when_some(fill, |b, fill| b.bg(fill))
            .when(art.is_some() && disabled, |b| b.opacity(0.64))
            .when(!disabled, |b| b.cursor_pointer().shadow_xs())
            .tooltip(tip(tooltip))
            .children(art.map(|art| img(art).absolute().inset_0().size_full()))
            .child(if busy {
                lucide(Lucide::LoaderCircle)
                    .size(px(16.))
                    .text_color(glyph)
                    .with_animation(
                        "send-spinner",
                        Animation::new(std::time::Duration::from_secs(1)).repeat(),
                        |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
                    )
                    .into_any_element()
            } else if resume {
                svg()
                    .path("app-icons/PlayFilled.svg")
                    .size(px(16.))
                    .text_color(glyph)
                    .into_any_element()
            } else if arrow {
                svg()
                    .path("app-icons/SendArrow.svg")
                    .size(px(14.))
                    .text_color(glyph)
                    .into_any_element()
            } else {
                lucide(icon)
                    .size(px(16.))
                    .text_color(glyph)
                    .into_any_element()
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if resume {
                    this.resume_thread(cx);
                } else if !disabled {
                    let modifiers = event.modifiers();
                    this.submit(running && (modifiers.platform || modifiers.control), window, cx)
                }
            }));
        h_flex()
            .flex_none()
            .gap_2()
            .child(mic)
            .child(send)
            // `withStopButton`: a stop still settling stays at the right edge while typing.
            .when(working && self.stop_pending, |h| h.child(self.render_stop(false, cx)))
            .into_any_element()
    }
}

impl Render for ComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prompt_font = crate::theme::fonts::get(cx);
        crate::debug::render("composer");
        // `showProviderSubagentBar`: the bar stands where the composer would.
        if let Some(thread) = self.read_only_subagent(cx) {
            return self.render_subagent_bar(&thread, window, cx);
        }
        self.subagent_tick = None;
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let has_question = self.has_question(cx);
        let choice_only = has_question
            && self.question_state(cx).is_some_and(|(_, questions, _)| {
                questions
                    .get(self.question_index)
                    .and_then(|q| q.get("allowCustomAnswer"))
                    .and_then(Value::as_bool)
                    == Some(false)
            });
        let project_required = self.project_selection_required(cx);
        // `dictationDisabled`: approvals, a missing project, an answer on its way, and
        // questions that take no custom answer.
        let dictation_disabled = self.approval(cx).is_some()
            || project_required
            || (has_question && self.sending)
            || choice_only;
        // The editor takes no text while a choice-only question or an answer owns it.
        let editor_locked = project_required || choice_only || (has_question && self.sending);
        let draft = matches!(self.route(cx), Route::Draft { .. });
        let menu = self.render_menu(window, cx).or_else(|| self.render_stash_menu(cx));
        let stash_badge = self.render_stash_badge(cx);
        let placeholder = self.render_placeholder(cx);
        let aria_label: SharedString = match self.route(cx) {
            Route::Thread(id) => self
                .stores
                .shell
                .read(cx)
                .shell
                .thread(&id)
                .map(|thread| t_with("Message {title}", &[("title", &thread.title)]).into())
                .unwrap_or_else(|| t_ctx("Message", "noun, label of the message input").into()),
            _ => t_ctx("Message", "noun, label of the message input").into(),
        };
        // `ComposerBannerStack`: an open question keeps only the machine's own trouble beside it.
        let mut shelf: Vec<notices::Notice> = [
            self.usage_limit_recovery_notice(cx),
            self.usage_limits_notice(cx),
            self.fresh_session_notice(cx),
            self.held_send_notice(cx),
            self.environment_notice(cx),
            self.reply_notice(cx),
        ]
        .into_iter()
        .flatten()
        .collect();
        if has_question {
            shelf.retain(notices::Notice::survives_question);
        }
        let joined = !shelf.is_empty();
        let question = self.render_question(joined, cx);
        let banners = notices::stack(shelf, question.is_some(), cx);
        // `ComposerBanner.Dock`: the notices and the question in a column, the stash badge at
        // its right, all tucked 1rem+1px under the composer's top edge.
        let has_column = !banners.is_empty() || question.is_some();
        let dock = (has_column || stash_badge.is_some()).then(|| {
            h_flex()
                .mx(px(22.))
                .mb(px(-notices::OVERLAP))
                .items_end()
                .gap_1()
                .when(has_column, |d| {
                    d.child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .children(banners)
                            .children(question),
                    )
                })
                .children(stash_badge)
                .into_any_element()
        });
        let attachments = self.render_attachments(cx);
        let held = self
            .send_held
            .as_ref()
            .is_some_and(|(key, _)| *key == self.route_key);
        let attach = (!has_question && self.file_limit(cx).is_some())
            .then(|| self.render_attach_button(cx));
        let open_picker = std::mem::take(&mut self.open_model_picker);
        let model_picker = self.render_model_picker(open_picker, cx);
        let view = cx.entity().downgrade();
        let chip_view = cx.entity().downgrade();
        let hover_view = cx.entity().downgrade();
        let chip_tips = std::rc::Rc::new(self.chip_tips(cx));
        self.sync_voice(dictation_disabled, cx);
        let voice_frozen = self.voice.read(cx).blocks_submission(cx);
        let voice_preview = self.voice.read(cx).preview(cx).map(|preview| {
            voice::preview_box(&preview.committed, &preview.tentative, false, cx).into_any_element()
        });
        let mic = self.voice.clone().into_any_element();
        let primary = self.render_primary(mic, cx);
        let open_mode = std::mem::take(&mut self.open_mode_menu);
        let runtime = self.render_runtime_mode(open_mode, cx);
        let thread_drop = self.thread_drop && cx.has_active_drag();
        let citation_editor = self.render_citation_editor(cx);
        let chip_popover = self.render_chip_popover(cx);
        let pull_request_preview = self.render_pull_request_preview(window, cx);
        let shell = v_flex()
            .relative()
            .w_full()
            .rounded(px(16.))
            .map(|s| super::popup::composer_glass(s, cx))
            .border_1()
            .border_color(extra.composer_outline)
            .when(!theme.is_dark(), |s| s.shadow_xs())
            // `in-data-[thread-context-over]:bg-accent/45 ring-1 ring-inset ring-primary/70`.
            .when(thread_drop, |s| {
                s.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(15.))
                        .bg(theme.accent.opacity(0.45))
                        .border_1()
                        .border_color(theme.primary.opacity(0.7)),
                )
            })
            .child(
                div()
                    // `px-4`, less the 4px side inset the xsmall editor keeps.
                    .px_3()
                    .pt_4()
                    .pb_2()
                    // `--font-composer` at `--font-size-prompt` (Appearance's typography).
                    .font_family(prompt_font.composer_family())
                    .text_size(px(prompt_font.prompt_size()))
                    .line_height(relative(1.625))
                    .key_context(self.key_context(cx))
                    .map(|editor| self.key_handlers(editor, cx))
                    .capture_key_down(cx.listener(Self::on_key_capture))
                    // The editor binds these keys to actions, which GPUI dispatches before any
                    // key-down listener, so the menu takes them in the capture phase.
                    .capture_action(cx.listener(|this, action: &input::Enter, window, cx| {
                        // A frozen draft still sends: dictation finishes first.
                        if !action.shift && this.voice.read(cx).blocks_submission(cx) {
                            cx.stop_propagation();
                            this.submit(action.secondary, window, cx);
                            return;
                        }
                        if !action.shift && !action.secondary {
                            this.menu_action("enter", window, cx);
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &input::MoveUp, window, cx| {
                        if !this.menu_action("up", window, cx)
                            && this.navigate_history(true, window, cx)
                        {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &input::MoveDown, window, cx| {
                        if !this.menu_action("down", window, cx)
                            && this.navigate_history(false, window, cx)
                        {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &input::IndentInline, window, cx| {
                        this.on_tab(window, cx)
                    }))
                    .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                        this.on_escape(window, cx)
                    }))
                    // A send waiting for uploads dims the draft (`composerSendHeld`).
                    .when(held, |d| d.opacity(0.65))
                    // `projectSelectionRequired` fades the surface's contents.
                    .when(project_required, |d| d.opacity(0.75))
                    .children(attachments)
                    // `composer-tiptap`: `leading-relaxed`, two lines minimum. The placeholder
                    // shares the editor's cell.
                    .child(
                        div().relative().w_full().child(
                        Textarea::new(&self.input)
                            .appearance(false)
                            .readonly(editor_locked || voice_frozen)
                            // Switching threads lands focus here, so the label names the thread.
                            .aria_label(aria_label)
                            .xsmall()
                            .font_family(prompt_font.composer_family())
                            .text_size(px(prompt_font.prompt_size()))
                            .line_height(relative(1.625))
                            .max_h(px(208.))
                            .token(move |token, _, cx| {
                                let icon = chip::token_icon(token.token().id());
                                let element = chip::render(
                                    &icon,
                                    token.token().label().clone(),
                                    token.is_selected(),
                                    cx,
                                )
                                .id(SharedString::from(format!("chip-{}", token.range().start)));
                                // `WorkspaceEntryTooltip`: a file chip names its path.
                                match icon {
                                    chip::ChipIcon::File(path) => element.tooltip(tip(path)).into_any_element(),
                                    _ => chip_tips::with_tip(element, chip_tips.get(token.token().id())),
                                }
                            })
                            .on_token_click(move |event, window, cx| {
                                let _ = chip_view
                                    .update(cx, |this, cx| this.open_chip(event, window, cx));
                            })
                            .on_token_hover(move |event, _, cx| {
                                let _ = hover_view.update(cx, |this, cx| this.hover_chip(event, cx));
                            })
                            .on_paste(move |item, window, cx| {
                                view.update(cx, |this, cx| this.paste(item, window, cx))
                                    .unwrap_or(false)
                            }),
                        )
                        .children(placeholder),
                    ),
            )
            .children(voice_preview)
            .child(
                h_flex()
                    .px_2()
                    .pb_2()
                    .when(has_question, |f| f.pt_2())
                    .gap_2()
                    .when(project_required, |f| f.opacity(0.75))
                    .children(attach)
                    .child(div().flex_1())
                    .child(model_picker)
                    // `ComposerPrimaryActions`: with a question pending the composer is narrower
                    // than its 780px breakpoint, so the dictation button and the pill sit 6px apart.
                    .child(primary),
            );
        // The menu hangs above the composer without resizing it, under its top edge.
        let shell = div()
            .relative()
            .w_full()
            .key_context("ChatComposer")
            .on_action(cx.listener(|this, _: &stash::StashPrompt, window, cx| {
                this.stash_key(window, cx)
            }))
            .children(menu)
            .child(shell)
            .children(citation_editor)
            .children(chip_popover)
            .children(pull_request_preview);
        if draft {
            // `ComposerSurface.ContextStrip`: workspace on the left, branch and permissions right.
            let strip = h_flex()
                .w_full()
                .px_2()
                .pt_2()
                .gap_2()
                .children(super::details::strip::host_view(cx))
                .children(super::details::strip::workspace_view(cx))
                .child(div().flex_1())
                .child(
                    h_flex()
                        .gap_1()
                        .children(super::details::strip::branch_view(cx))
                        .child(runtime),
                );
            return self
                .accept_thread_drops(v_flex(), cx)
                .relative()
                .w_full()
                .children(dock)
                .child(shell)
                .child(strip)
                .child(self.measure())
                .into_any_element();
        }
        // Composer context: an active thread keeps its workspace and branch below the composer,
        // and its permissions stay in the footer.
        let workspace = super::details::strip::workspace_view(cx);
        let branch = super::details::strip::branch_view(cx);
        let strip = (workspace.is_some() || branch.is_some()).then(|| {
            h_flex()
                .w_full()
                .px_2()
                .pt_2()
                .gap_2()
                .children(workspace)
                .child(div().flex_1())
                .children(branch)
        });
        self.accept_thread_drops(div(), cx)
            .relative()
            .w_full()
            .flex_none()
            .flex()
            .justify_center()
            .px(super::chat::lane_gutter(window))
            .pt_2()
            .pb(px(20.))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(super::chat::lane_max(cx)))
                    .children(dock)
                    .child(shell)
                    .children(strip),
            )
            .child(self.measure())
            .into_any_element()
    }
}

impl ComposerView {
    /// Reports the root's height after layout, so the cached slot can follow it.
    fn measure(&self) -> impl IntoElement {
        let height = self.height.clone();
        let on_resize = self.on_resize.clone();
        canvas(
            move |bounds, _, cx| {
                if height.get() != bounds.size.height {
                    height.set(bounds.size.height);
                    if let Some(on_resize) = &on_resize {
                        on_resize(cx);
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

fn context_chip_base(id: &'static str, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let color = if theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.foreground.opacity(0.7)
    };
    let hover = theme.foreground;
    let accent = theme.accent;
    h_flex()
        .id(id)
        .flex_none()
        .h_6()
        .px(px(8.))
        .gap_1p5()
        .rounded(px(8.))
        .tw_xs()
        .text_color(color)
        .cursor_pointer()
        .hover(move |s| s.bg(accent).text_color(hover))
}

/// `ComposerBanner.Root` attached above the composer: inset `--chat-composer-drawer-inset` a
/// side, with its last 1rem+1px tucked under the composer's top edge. A `joined` one continues
/// the notices above it.
fn attached_banner(joined: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    const OVERLAP: f32 = notices::OVERLAP;
    v_flex()
        .px_1()
        .pb(px(4. + OVERLAP))
        .tw_xs()
        .border_1()
        .border_color(extra.composer_outline)
        .map(|b| super::popup::composer_glass(b, cx))
        .map(|b| {
            if joined {
                b.border_t_0().pt(px(5.))
            } else {
                b.pt_1().rounded_t(px(16.))
            }
        })
        .when(!theme.is_dark() && !joined, |b| b.shadow_xs())
}

/// The question's radio (`OptionRadio`): a 16px ring, filled primary with a dot when checked.
fn option_radio(checked: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_4()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if checked {
            theme.primary
        } else {
            theme.foreground.opacity(0.55)
        })
        .bg(if checked { theme.primary } else { theme.background })
        .when(!checked, |d| d.shadow_xs())
        .when(checked, |d| {
            d.child(div().size(px(6.)).rounded_full().bg(theme.primary_foreground))
        })
}

/// `CheckboxMark` (contrast variant) for multi-select questions.
fn checkbox_mark(checked: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_4()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if checked {
            theme.primary
        } else {
            theme.foreground.opacity(0.55)
        })
        .bg(if checked { theme.primary } else { theme.background })
        .when(checked, |d| {
            d.child(
                lucide(Lucide::Check)
                    .size(px(12.))
                    .text_color(theme.primary_foreground),
            )
        })
}
