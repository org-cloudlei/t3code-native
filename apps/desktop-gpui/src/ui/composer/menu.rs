//! The composer's `/`, `$`, `#` and `@` menu: `ComposerCommandMenu.tsx` attached above the composer as
//! `ComposerCommandMenuLayer.tsx` places it, its items as `useComposerMenuItems.ts` builds them,
//! and selection as `onSelectComposerItem` in `ChatComposer.tsx` applies it.

use super::ComposerView;
use super::machines::Machine;
use super::pull_requests::Candidate;
use super::search::{
    self, Builtin, Skill, SlashCommand, SlashItem, Trigger, TriggerKind, detect_trigger,
};
use crate::commands;
use crate::i18n::{t, t_ctx};
use crate::model::palette::{MentionThread, mention_candidates};
use crate::model::prompt;
use crate::model::str_field;
use crate::state::Route;
use crate::theme;
use crate::ui::file_icon::file_icon;
use crate::ui::model_picker::{MentionModel, mention_models};
use crate::ui::widgets::{Typography, lucide, provider_logo};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// `COMPOSER_PATH_SEARCH_LIMIT`.
const PATH_LIMIT: usize = 80;
/// `PROJECT_PATH_SEARCH_DEBOUNCE_MS`.
const PATH_DEBOUNCE: Duration = Duration::from_millis(120);
/// `PROVIDER_WORKSPACE_SNAPSHOT_TTL_MS`.
const SNAPSHOT_TTL: Duration = Duration::from_secs(5 * 60);
/// `max-h-72` on the list's scroll area.
const LIST_MAX_HEIGHT: f32 = 288.;
/// The attached surface's last `1rem + 1px`, tucked under the composer.
const OVERLAP: f32 = 17.;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum MenuItem {
    Path { path: String, directory: bool },
    Slash(SlashItem),
    Skill(Skill),
    Thread(MentionThread),
    Model(MentionModel),
    PullRequest {
        candidate: Candidate,
        description: String,
    },
    Machine(Machine),
}

impl MenuItem {
    fn id(&self) -> String {
        match self {
            MenuItem::Path { path, directory } => {
                format!(
                    "path:{}:{path}",
                    if *directory { "directory" } else { "file" }
                )
            }
            MenuItem::Slash(item) => match &item.command {
                SlashCommand::Builtin(builtin) => format!("slash:{}", builtin.name()),
                SlashCommand::Provider(name) => format!("provider-slash-command:{name}"),
                SlashCommand::Skill(skill) => format!("skill:{}", skill.name),
            },
            MenuItem::Skill(skill) => format!("skill:{}", skill.name),
            MenuItem::Thread(thread) => format!("thread:{}:{}", thread.environment_id, thread.id),
            MenuItem::Model(model) => format!("model:{}:{}", model.instance, model.slug),
            MenuItem::PullRequest { candidate, .. } => {
                format!("pull-request:{}:{}", candidate.project_id, candidate.key())
            }
            MenuItem::Machine(machine) => format!("environment:{}", machine.environment_id),
        }
    }

    fn description(&self) -> String {
        match self {
            MenuItem::Path { path, .. } => path
                .rfind('/')
                .map(|slash| crate::ui::text::nfc(&path[..slash]).into_owned())
                .unwrap_or_default(),
            MenuItem::Slash(item) => item.description.clone(),
            MenuItem::Skill(skill) => skill.menu_description(&t("Run provider skill")),
            MenuItem::Thread(thread) => thread.description.clone(),
            MenuItem::Model(model) => model.description.clone(),
            MenuItem::PullRequest { description, .. } => description.clone(),
            MenuItem::Machine(_) => t_ctx("Machine", "noun, search result type"),
        }
    }
}

/// A row's description: the row, where it was laid out, and how wide its text is.
type Described = (usize, Bounds<Pixels>, Pixels);

/// The open menu: its trigger, ranked items and the row the keyboard or pointer last chose.
pub(super) struct Menu {
    pub(super) trigger: Trigger,
    items: Vec<MenuItem>,
    /// The highlighted item and the search it was highlighted under.
    highlighted: Option<(String, String)>,
    loading: bool,
    /// What an empty `#` list says (`emptyState`).
    empty: Option<String>,
    /// The highlighted row's description as last laid out: its row, bounds and text width.
    description: Rc<Cell<Option<Described>>>,
    /// The highlighted item whose description tooltip a scroll closed.
    dismissed: Option<String>,
}

/// `@` search results, the target they answer (`ComposerPathSearchTarget`) and the one in flight.
#[derive(Default)]
pub(super) struct PathResults {
    cwd: String,
    query: String,
    entries: Vec<(String, bool)>,
    pending: Option<(String, String)>,
}

/// A provider's skills, and its commands as name and description.
pub(super) type Catalog = (Vec<Skill>, Vec<(String, String)>);

/// One workspace's catalog (`ServerProviderWorkspaceSnapshot`) and when it was asked for.
pub(super) struct Snapshot {
    requested: Instant,
    found: Option<Catalog>,
}

fn search_key(trigger: &Trigger) -> String {
    format!("{:?}:{}", trigger.kind, trigger.query.trim().to_lowercase())
}

/// The query `@` searches with: trimmed and capped at 256 characters.
fn path_query(trigger: &Trigger) -> String {
    trigger.query.trim().chars().take(256).collect()
}

fn parse_skills(value: Option<&Value>) -> Vec<Skill> {
    value
        .and_then(Value::as_array)
        .map(|skills| skills.iter().filter_map(Skill::parse).collect())
        .unwrap_or_default()
}

/// `ServerProviderSlashCommand`s as name and the description the menu shows.
fn parse_commands(value: Option<&Value>) -> Vec<(String, String)> {
    value
        .and_then(Value::as_array)
        .map(|commands| {
            commands
                .iter()
                .filter_map(|command| {
                    let name = str_field(command, "name")?.to_owned();
                    let description = str_field(command, "description")
                        .or_else(|| command.pointer("/input/hint").and_then(Value::as_str))
                        .map_or_else(|| t("Run provider command"), str::to_owned);
                    Some((name, description))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The workspace snapshot for `cwd` in a `ServerProvider`, if the server sent one.
fn workspace_snapshot<'a>(provider: &'a Value, cwd: &str) -> Option<&'a Value> {
    provider
        .get("workspaceSnapshots")?
        .as_array()?
        .iter()
        .find(|snapshot| str_field(snapshot, "cwd") == Some(cwd))
}

impl ComposerView {
    /// The selected model's provider instance.
    fn provider_instance(&self, cx: &App) -> Option<String> {
        self.model_selection(cx)?
            .get("instanceId")?
            .as_str()
            .map(str::to_owned)
    }

    /// `resolveProviderSkillsForCwd` and `resolveProviderSlashCommandsForCwd`, preferring the
    /// snapshot this composer last fetched.
    pub(super) fn provider_catalog(&self, cx: &App) -> Catalog {
        let Some(instance) = self.provider_instance(cx) else {
            return Default::default();
        };
        let cwd = self.cwd(cx).unwrap_or_default();
        if let Some(Snapshot {
            found: Some(found), ..
        }) = self.snapshots.get(&format!("{instance}\u{0}{cwd}"))
        {
            return found.clone();
        }
        let config = &self.stores.view_config(cx).read(cx).config;
        let Some(provider) = config.provider(&instance) else {
            return Default::default();
        };
        let source = workspace_snapshot(&provider.raw, &cwd).unwrap_or(&provider.raw);
        (
            parse_skills(source.get("skills")),
            parse_commands(source.get("slashCommands")),
        )
    }

    /// Asks the server to scan the workspace's skills once per TTL, as the web composer does
    /// while it is open (`useProviderWorkspaceSnapshotRefresh`).
    fn refresh_snapshot(&mut self, cx: &mut Context<Self>) {
        let (Some(instance), Some(cwd)) = (self.provider_instance(cx), self.cwd(cx)) else {
            return;
        };
        let key = format!("{instance}\u{0}{cwd}");
        if self
            .snapshots
            .get(&key)
            .is_some_and(|s| s.requested.elapsed() < SNAPSHOT_TTL)
        {
            return;
        }
        let previous = self.snapshots.remove(&key).and_then(|s| s.found);
        self.snapshots.insert(
            key.clone(),
            Snapshot {
                requested: Instant::now(),
                found: previous,
            },
        );
        let reply = self.stores.client.call_with_reply(
            "server.refreshProviders",
            json!({"instanceId": instance, "cwd": cwd}),
        );
        self.snapshot_task = Some(cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let found = match &result {
                    Ok(Ok(value)) => value
                        .get("providers")
                        .and_then(Value::as_array)
                        .and_then(|providers| {
                            providers
                                .iter()
                                .find(|p| str_field(p, "instanceId") == Some(instance.as_str()))
                        })
                        .and_then(|provider| workspace_snapshot(provider, &cwd))
                        .map(|snapshot| {
                            (
                                parse_skills(snapshot.get("skills")),
                                parse_commands(snapshot.get("slashCommands")),
                            )
                        }),
                    _ => None,
                };
                if let Some(snapshot) = this.snapshots.get_mut(&key) {
                    snapshot.found = found.or(snapshot.found.take());
                }
                this.snapshot_task = None;
                this.refresh_menu(cx);
            });
        }));
    }

    fn scanning_snapshot(&self, cx: &App) -> bool {
        self.snapshot_task.is_some()
            && self
                .provider_instance(cx)
                .zip(self.cwd(cx))
                .is_some_and(|(i, c)| {
                    self.snapshots
                        .get(&format!("{i}\u{0}{c}"))
                        .is_some_and(|s| s.found.is_none())
                })
    }

    /// A thread with messages and no question or approval owning the composer.
    fn has_conversation(&self, cx: &App) -> bool {
        let Route::Thread(_) = self.route(cx) else {
            return false;
        };
        let detail = &self.thread.read(cx).detail;
        detail
            .items
            .iter()
            .any(|i| matches!(i.kind.as_str(), "user_message" | "assistant_message"))
            && detail.pending_requests().is_empty()
    }

    /// `hasCompactableConversation`: the first page of an agent-started thread or a long turn can
    /// hold no user message, while the thread has one before the window.
    fn conversation_before_window(&self, cx: &App) -> bool {
        let Route::Thread(id) = self.route(cx) else {
            return false;
        };
        let detail = &self.thread.read(cx).detail;
        detail.history.has_more
            && detail.pending_requests().is_empty()
            && self
                .stores
                .shell
                .read(cx)
                .shell
                .thread(&id)
                .is_some_and(|t| t.latest_user_message_at.is_some())
    }

    /// `freshSessionCommandAvailable`: `/clear` needs a server that can start a fresh session.
    pub(super) fn fresh_session_available(&self, cx: &App) -> bool {
        self.has_conversation(cx)
            && self
                .stores
                .config
                .read(cx)
                .config
                .capability("freshContext")
    }

    /// `useComposerMenuItems` for `/`.
    fn slash_items(&self, trigger: &Trigger, cx: &App) -> Vec<MenuItem> {
        let thread = matches!(self.route(cx), Route::Thread(_));
        let fresh = self.fresh_session_available(cx);
        let text = self.input.read(cx).value().to_string();
        // `compactSlashCommandAvailable`: `/compact` only as the whole message.
        let blank = |part: Option<&str>| part.is_some_and(|p| p.trim().is_empty());
        let compact = (self.has_conversation(cx) || self.conversation_before_window(cx))
            && blank(text.get(..trigger.start))
            && blank(text.get(trigger.end..))
            && self.route_attachments().is_empty();
        let builtin = |builtin, description: String| SlashItem {
            command: SlashCommand::Builtin(builtin),
            description,
        };
        let mut items = vec![builtin(Builtin::Model, t("Switch response model for this thread"))];
        if thread {
            items.push(builtin(Builtin::Side, t("Ask a side question in a new side chat")));
            items.push(builtin(Builtin::Btw, t("Same as /side")));
        }
        if fresh {
            items.push(builtin(Builtin::Clear, t("Start a fresh session; earlier messages stay visible")));
        }
        let (skills, commands) = self.provider_catalog(cx);
        let prefs = &self.stores.prefs.read(cx).prefs;
        let skills = if crate::ui::settings::client_value(prefs, "showSkillsInSlashMenu")
            .as_bool()
            .unwrap_or(true)
        {
            search::invocable_skills(&skills)
        } else {
            Vec::new()
        };
        // T3's `/clear` replaces the provider's, which would clear a session T3 still treats as live.
        items.extend(
            search::provider_commands_beside_skills(&commands, &skills)
                .filter(|(name, _)| (name != "compact" || compact) && (name != "clear" || !fresh))
                .map(|(name, description)| SlashItem {
                    command: SlashCommand::Provider(name.clone()),
                    description: description.clone(),
                }),
        );
        items.extend(skills.into_iter().map(|skill| SlashItem {
            description: skill.menu_description(""),
            command: SlashCommand::Skill(skill),
        }));
        let items = search::slash_items_for_position(items, trigger.start == 0);
        search::search_slash_items(items, &trigger.query)
            .into_iter()
            .map(MenuItem::Slash)
            .collect()
    }

    /// Rebuilds the open menu's items; `@` results come from the last search, which this
    /// schedules when the query moved on.
    pub(super) fn refresh_menu(&mut self, cx: &mut Context<Self>) {
        let Some(trigger) = self.menu.as_ref().map(|m| m.trigger.clone()) else {
            return;
        };
        let (items, loading) = match trigger.kind {
            TriggerKind::Path => {
                let cwd = self.cwd(cx).unwrap_or_default();
                let query = path_query(&trigger);
                let current = self.paths.cwd == cwd && self.paths.query == query;
                let target = Some((cwd.clone(), query.clone()));
                if !current && !cwd.is_empty() && self.paths.pending != target {
                    self.paths.pending = target;
                    self.search_paths(cwd.clone(), query, cx);
                }
                // Threads, then machines, then models, then files (`useComposerMenuItems`).
                let current_thread = match self.route(cx) {
                    Route::Thread(id) => Some(id),
                    _ => None,
                };
                let places = self.mention_places(cx);
                let shell = &self.stores.shell.read(cx).shell;
                let key = (shell.sequence, shell.threads.len(), current_thread.clone(), places.linked.clone());
                if self.mention_threads.as_ref().is_none_or(|(k, _)| *k != key) {
                    let candidates = mention_candidates(shell, current_thread.as_deref(), |thread| places.place(thread));
                    self.mention_threads = Some((key, candidates));
                }
                let mut items: Vec<MenuItem> = self
                    .mention_threads
                    .as_ref()
                    .map(|(_, candidates)| candidates.rank(&trigger.query, self.mounted_ms))
                    .unwrap_or_default()
                    .into_iter()
                    .map(MenuItem::Thread)
                    .collect();
                items.extend(self.machine_items(&trigger, cx).into_iter().map(MenuItem::Machine));
                items.extend(
                    mention_models(&self.stores.view_config(cx).read(cx).config, &trigger.query)
                        .into_iter()
                        .map(MenuItem::Model),
                );
                items.extend(self.paths.entries.iter().map(|(path, directory)| MenuItem::Path {
                    path: path.clone(),
                    directory: *directory,
                }));
                (items, !current && !cwd.is_empty())
            }
            TriggerKind::PullRequest => {
                let shown = self.pull_request_items(&trigger, cx);
                if let Some(menu) = self.menu.as_mut() {
                    menu.empty = Some(shown.empty);
                }
                let items = shown
                    .items
                    .into_iter()
                    .map(|(candidate, description)| MenuItem::PullRequest {
                        candidate,
                        description,
                    })
                    .collect();
                (items, shown.loading)
            }
            TriggerKind::SlashCommand => {
                self.refresh_snapshot(cx);
                (self.slash_items(&trigger, cx), self.scanning_snapshot(cx))
            }
            TriggerKind::Skill => {
                self.refresh_snapshot(cx);
                let (skills, _) = self.provider_catalog(cx);
                let items = search::search_skills(&skills, &trigger.query)
                    .into_iter()
                    .map(MenuItem::Skill)
                    .collect();
                (items, self.scanning_snapshot(cx))
            }
        };
        if let Some(menu) = self.menu.as_mut() {
            menu.items = items;
            menu.loading = loading;
        }
        cx.notify();
    }

    /// `projects.searchEntries` after the web's debounce; the previous results stay up meanwhile.
    fn search_paths(&mut self, cwd: String, query: String, cx: &mut Context<Self>) {
        let client = self.stores.client.clone();
        self.path_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATH_DEBOUNCE).await;
            let reply = client.call_with_reply(
                "projects.searchEntries",
                json!({"cwd": cwd, "query": query, "limit": PATH_LIMIT}),
            );
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let entries = match result {
                    Ok(Ok(value)) => value
                        .get("entries")
                        .and_then(Value::as_array)
                        .map(|entries| {
                            entries
                                .iter()
                                .filter_map(|e| {
                                    Some((
                                        str_field(e, "path")?.to_owned(),
                                        str_field(e, "kind") == Some("directory"),
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                this.paths = PathResults {
                    cwd,
                    query,
                    entries,
                    pending: None,
                };
                this.path_task = None;
                this.refresh_menu(cx);
            });
        }));
    }

    /// After an edit (`setTrigger`): the trigger at the caret opens its menu unless Escape
    /// dismissed that same trigger.
    pub(super) fn sync_menu(&mut self, cx: &mut Context<Self>) {
        let at_chip = self.caret_at_chip(cx);
        let state = self.input.read(cx);
        let candidate = detect_trigger(&state.value(), state.cursor()).filter(|_| !at_chip);
        if candidate
            .as_ref()
            .zip(self.dismissed.as_ref())
            .is_some_and(|(c, d)| c.same(d))
        {
            self.close_menu();
            return;
        }
        self.dismissed = None;
        let Some(trigger) = candidate else {
            self.close_menu();
            return;
        };
        match self.menu.as_mut() {
            Some(menu) => {
                if search_key(&menu.trigger) != search_key(&trigger) {
                    self.menu_scroll.scroll_to_item(0);
                }
                menu.trigger = trigger;
            }
            None => {
                self.menu_scroll.scroll_to_item(0);
                self.menu = Some(Menu {
                    trigger,
                    items: Vec::new(),
                    highlighted: None,
                    loading: false,
                    empty: None,
                    description: Rc::default(),
                    dismissed: None,
                })
            }
        }
        self.refresh_menu(cx);
    }

    /// After the caret moved without an edit (`followCaret`): a menu survives only while the
    /// caret stays in its token, and leaving a dismissed token forgets the dismissal.
    pub(super) fn follow_caret(&mut self, cx: &mut Context<Self>) {
        if self.menu.is_none() && self.dismissed.is_none() {
            return;
        }
        let at_chip = self.caret_at_chip(cx);
        let state = self.input.read(cx);
        let candidate = detect_trigger(&state.value(), state.cursor()).filter(|_| !at_chip);
        let at = |trigger: &Trigger| candidate.as_ref().is_some_and(|c| c.same(trigger));
        if self.dismissed.as_ref().is_some_and(|d| !at(d)) {
            self.dismissed = None;
        }
        if self.menu.as_ref().is_some_and(|m| !at(&m.trigger)) {
            self.close_menu();
            cx.notify();
        }
    }

    pub(super) fn close_menu(&mut self) {
        self.menu = None;
        self.path_task = None;
        self.paths.pending = None;
        self.close_pull_requests();
    }

    /// `resolveComposerMenuActiveItemId`: the highlighted row while its search stands, else the
    /// first.
    fn active_index(&self) -> Option<usize> {
        let menu = self.menu.as_ref()?;
        if menu.items.is_empty() {
            return None;
        }
        let key = search_key(&menu.trigger);
        menu.highlighted
            .as_ref()
            .filter(|(_, highlighted_key)| *highlighted_key == key)
            .and_then(|(id, _)| menu.items.iter().position(|item| item.id() == *id))
            .or(Some(0))
    }

    fn highlight(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.as_mut()
            && let Some(item) = menu.items.get(index)
        {
            menu.highlighted = Some((item.id(), search_key(&menu.trigger)));
            cx.notify();
        }
    }

    /// The menu's keys (`composerCommandKeyHandler`); true when one was used.
    pub(super) fn menu_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = &self.menu else {
            return false;
        };
        let modifiers = keystroke.modifiers;
        let plain = !modifiers.shift && !modifiers.control && !modifiers.platform && !modifiers.alt;
        let count = menu.items.len();
        match keystroke.key.as_str() {
            "escape" => {
                self.dismissed = Some(menu.trigger.clone());
                self.close_menu();
                cx.notify();
                true
            }
            "down" | "up" if plain && count > 0 => {
                let index = self.active_index().unwrap_or(0);
                let next = if keystroke.key == "down" {
                    (index + 1) % count
                } else {
                    (index + count - 1) % count
                };
                self.highlight(next, cx);
                self.menu_scroll.scroll_to_item(next);
                true
            }
            "enter" | "tab" if plain && count > 0 => {
                if let Some(index) = self.active_index() {
                    self.select(index, window, cx);
                }
                true
            }
            _ => false,
        }
    }

    /// Replaces `start..end` of the prompt, leaving the caret after the replacement, as one undo
    /// step (`applyPromptReplacement`).
    pub(super) fn replace_range(
        &mut self,
        start: usize,
        end: usize,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remember(replacement);
        self.input.update(cx, |state, cx| {
            state.set_selected_range(start..end, cx);
            state.replace(replacement.to_owned(), window, cx);
        });
        self.reconcile_tokens(super::tokens::Derive::Inserted, cx);
        self.sync_menu(cx);
    }

    /// `insertComposerTextAtEnd` with a leading boundary.
    pub(super) fn insert_at_end(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = self.input.read(cx).value().to_string();
        let lead = if value.is_empty() || value.ends_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        let end = value.len();
        self.replace_range(end, end, &format!("{lead}{text}"), window, cx);
    }

    /// `onSelectComposerItem`.
    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.menu else {
            return;
        };
        let Some(item) = menu.items.get(index).cloned() else {
            return;
        };
        let trigger = menu.trigger.clone();
        let text = self.input.read(cx).value().to_string();
        let insert =
            |this: &mut Self, replacement: String, window: &mut Window, cx: &mut Context<Self>| {
                let end = search::replacement_end(&text, trigger.end, &replacement);
                this.replace_range(trigger.start, end, &replacement, window, cx);
            };
        match item {
            MenuItem::Path { path, .. } => {
                // `isPathSuggestionCurrent`: results for an older query never land.
                if self.paths.query != path_query(&trigger)
                    || Some(&self.paths.cwd) != self.cwd(cx).as_ref()
                {
                    return;
                }
                insert(self, format!("{} ", commands::file_link(&path)), window, cx);
            }
            MenuItem::Thread(thread) => {
                if trigger.kind != TriggerKind::Path {
                    return;
                }
                let Some(title) = self
                    .stores
                    .shell
                    .read(cx)
                    .shell
                    .thread(&thread.id)
                    .map(|t| t.title.clone())
                else {
                    return;
                };
                let record = prompt::thread_record(&thread.environment_id, &thread.id, &title);
                let Some((context_id, kind, label)) = prompt::record_reference(&record) else {
                    return;
                };
                let records = self.thread_contexts.entry(self.route_key.clone()).or_default();
                // One record per thread, so attaching it again reuses its chip.
                if !records
                    .iter()
                    .any(|r| r.get("contextId").and_then(Value::as_str) == Some(&context_id))
                {
                    records.push(record);
                }
                let reference = prompt::context_reference(&kind, &context_id, &label);
                insert(self, format!("{reference} "), window, cx);
            }
            MenuItem::Model(model) => {
                if trigger.kind != TriggerKind::Path {
                    return;
                }
                let mention = prompt::model_mention(&model.instance, &model.slug);
                insert(self, format!("{mention} "), window, cx);
            }
            MenuItem::PullRequest { candidate, .. } => {
                self.insert_pull_request(&trigger, &candidate, window, cx)
            }
            MenuItem::Machine(machine) => self.insert_machine(&trigger, &machine, window, cx),
            MenuItem::Slash(SlashItem {
                command: SlashCommand::Builtin(builtin),
                ..
            }) => match builtin {
                Builtin::Model => {
                    self.replace_range(trigger.start, trigger.end, "", window, cx);
                    self.open_model_picker = true;
                }
                Builtin::Clear => {
                    self.replace_range(trigger.start, trigger.end, "", window, cx);
                    self.arm_fresh_session(cx);
                }
                Builtin::Side | Builtin::Btw => {
                    let replacement = format!("/{} ", builtin.name());
                    self.replace_range(trigger.start, trigger.end, &replacement, window, cx);
                }
            },
            MenuItem::Slash(SlashItem {
                command: SlashCommand::Provider(name),
                ..
            }) if name == crate::model::usage_limits::COMMAND && self.usage_limits_offered(cx) => {
                self.replace_range(trigger.start, trigger.end, "", window, cx);
                self.open_usage_limits(cx);
            }
            MenuItem::Slash(SlashItem {
                command: SlashCommand::Provider(name),
                ..
            }) => insert(self, format!("/{name} "), window, cx),
            MenuItem::Slash(SlashItem {
                command: SlashCommand::Skill(skill),
                ..
            })
            | MenuItem::Skill(skill) => insert(self, format!("${} ", skill.name), window, cx),
        }
        if !self.open_model_picker {
            self.focus(window, cx);
        }
        cx.notify();
    }

    /// The menu above the composer: `ComposerBanner.Surface` inset 22px a side with its bottom
    /// under the composer, the list capped at 288px.
    pub(super) fn render_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let kind = menu.trigger.kind;
        let active = self.active_index();
        let body = if menu.items.is_empty() {
            let text: String = match (kind, menu.loading) {
                (TriggerKind::Path, true) => t("Searching workspace files..."),
                (TriggerKind::PullRequest, true) => t("Finding pull request..."),
                (_, true) => t("Searching workspace skills..."),
                (TriggerKind::Skill, false) => t("No skills found. Try / to browse provider commands."),
                (TriggerKind::Path, false) => t("No matching files or folders."),
                (TriggerKind::PullRequest, false) => menu.empty.clone().unwrap_or_default(),
                (TriggerKind::SlashCommand, false) => t("No matching command."),
            };
            // `px-5 pt-3.5 pb-7`, less the surface's 1px border.
            div()
                .pl(px(19.))
                .pr(px(19.))
                .pt(px(13.))
                .pb(px(28.))
                .tw_xs()
                .text_color(extra.secondary_label)
                .child(text)
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = menu
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| self.render_item(index, item, kind, active == Some(index), cx))
                .collect();
            // `p-2`, less the surface's 1px border.
            v_flex()
                .id("composer-menu-list")
                .max_h(px(LIST_MAX_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(&self.menu_scroll)
                // Scrolling closes the highlighted row's description tooltip.
                .on_scroll(cx.listener(|this, _, _, cx| {
                    let active = this.active_index();
                    if let Some(menu) = this.menu.as_mut() {
                        let id = active.and_then(|index| menu.items.get(index)).map(MenuItem::id);
                        if id.is_some() && menu.dismissed != id {
                            menu.dismissed = id;
                            cx.notify();
                        }
                    }
                }))
                .px(px(7.))
                .pt(px(7.))
                .pb(px(8.))
                .children(rows)
                .into_any_element()
        };
        let description_tip = self.description_tip(active, window, cx);
        let surface = v_flex()
            .id("composer-menu")
            .occlude()
            .mx(px(22.))
            .mb(px(-OVERLAP))
            .pb(px(OVERLAP))
            .rounded_t(px(16.))
            .border_1()
            .border_color(extra.composer_outline)
            .map(|s| super::super::popup::composer_glass(s, cx))
            .when(!theme.is_dark(), |s| s.shadow_xs())
            .text_color(theme.foreground)
            .child(body);
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_full()
                .child(surface)
                .children(description_tip)
                .into_any_element(),
        )
    }

    /// The highlighted row's description in a tooltip while it is cut off
    /// (`descriptionTruncated && !descriptionDismissed`): `TooltipPopup` above it, centered.
    fn description_tip(&self, active: Option<usize>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let index = active?;
        let (at, bounds, width) = menu.description.get()?;
        let item = menu.items.get(index)?;
        if at != index || width <= bounds.size.width + px(0.5) || menu.dismissed.as_ref() == Some(&item.id()) {
            return None;
        }
        let tooltip = gpui_kit::component::tooltip::Tooltip::new(item.description()).build(window, cx);
        let estimate = (width + px(18.)).min(px(320.));
        Some(
            deferred(
                anchored()
                    .position(point(bounds.center().x - estimate / 2., bounds.top() - px(4.)))
                    .anchor(Anchor::BottomLeft)
                    .snap_to_window_with_margin(px(8.))
                    .child(div().max_w(px(320.)).child(tooltip)),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_item(
        &self,
        index: usize,
        item: &MenuItem,
        kind: TriggerKind,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let label = match item {
            MenuItem::Path { path, .. } => crate::ui::text::nfc(path.rsplit('/').next().unwrap_or(path)).into_owned(),
            MenuItem::Slash(SlashItem { command, .. }) => match command {
                SlashCommand::Builtin(builtin) => format!("/{}", builtin.name()),
                SlashCommand::Provider(name) => format!("/{name}"),
                SlashCommand::Skill(skill) => skill.label().to_owned(),
            },
            MenuItem::Skill(skill) => skill.label().to_owned(),
            MenuItem::Thread(thread) => thread.title.clone(),
            MenuItem::Model(model) => model.label.clone(),
            MenuItem::PullRequest { candidate, .. } => format!("#{}", candidate.number),
            MenuItem::Machine(machine) => machine.label.clone(),
        };
        let slash_skill = matches!(
            item,
            MenuItem::Slash(SlashItem {
                command: SlashCommand::Skill(_),
                ..
            })
        );
        let source = match item {
            MenuItem::Skill(skill)
            | MenuItem::Slash(SlashItem {
                command: SlashCommand::Skill(skill),
                ..
            }) => Some(skill.source()),
            _ => None,
        };
        h_flex()
            .id(("composer-menu-item", index))
            .min_h(px(28.))
            .px_2()
            .py_1p5()
            .gap_2()
            .rounded(px(8.))
            .cursor_pointer()
            .when(active, |row| {
                row.bg(theme.accent).text_color(theme.accent_foreground)
            })
            .when_some(
                match item {
                    MenuItem::Path { path, directory } => Some(file_icon(path, *directory, cx)),
                    MenuItem::Thread(_) => Some(
                        lucide(Lucide::MessagesSquare)
                            .size(px(16.))
                            .flex_none()
                            .text_color(extra.secondary_label)
                            .into_any_element(),
                    ),
                    MenuItem::Model(model) => Some(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .child(provider_logo(&model.driver, 16., cx))
                            .into_any_element(),
                    ),
                    MenuItem::Machine(machine) => Some(
                        lucide(crate::environment::machine_icon(&machine.machine))
                            .size(px(16.))
                            .flex_none()
                            .text_color(extra.secondary_label)
                            .into_any_element(),
                    ),
                    MenuItem::PullRequest { candidate, .. } => {
                        let (icon, tone) = crate::ui::pull_request::parts::state_glyph(candidate.state_key(), cx);
                        Some(icon.size(px(16.)).flex_none().text_color(tone).into_any_element())
                    }
                    _ => None,
                },
                |row, icon| row.child(icon),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .min_w_0()
                            .max_w(relative(0.45))
                            .truncate()
                            .tw_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(if slash_skill {
                                const PREFIX: &str = "/skill:";
                                StyledText::new(format!("{PREFIX}{label}"))
                                    .with_highlights([(
                                        0..PREFIX.len(),
                                        HighlightStyle {
                                            color: Some(extra.secondary_label),
                                            ..Default::default()
                                        },
                                    )])
                                    .into_any_element()
                            } else {
                                label.into_any_element()
                            }),
                    )
                    .child({
                        let description = item.description();
                        let measure = active.then(|| {
                            let cell = self.menu.as_ref().map(|m| m.description.clone()).unwrap_or_default();
                            let (text, family) = (SharedString::from(description.clone()), theme.font_family.clone());
                            canvas(
                                move |bounds, window, _| {
                                    let run = TextRun {
                                        len: text.len(),
                                        font: font(family.clone()),
                                        color: black(),
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    };
                                    let width = window.text_system().shape_line(text.clone(), px(12.), &[run], None).width;
                                    let next = Some((index, bounds, width));
                                    if cell.get() != next {
                                        cell.set(next);
                                        window.refresh();
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0()
                        });
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .tw_xs()
                            .text_color(extra.secondary_label)
                            .child(description)
                            .children(measure)
                    })
                    .when_some(source, |row, (short, _)| {
                        row.child(skill_badge(item_source_icon(short), source_label(short, kind == TriggerKind::Skill), cx))
                    }),
            )
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.active_index() != Some(index) {
                    this.highlight(index, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.select(index, window, cx)))
            .into_any_element()
    }
}

/// `SKILL_SOURCE_ICON_BY_KIND`.
fn item_source_icon(short: &str) -> Lucide {
    match short {
        "App" => Lucide::Blocks,
        "Repo" | "Project" => Lucide::Folder,
        "Personal" => Lucide::UserRound,
        "System" => Lucide::Settings,
        _ => Lucide::Package,
    }
}

/// `SkillSourceBadge`: `Badge variant="secondary"` at its desktop size.
/// `SKILL_SOURCE_LABEL_BY_KIND`: the badge, or with " Skill" in the `$` menu.
fn source_label(short: &str, skill: bool) -> String {
    const BADGE: &str = "skill source badge";
    match (short, skill) {
        ("App", false) => t_ctx("App", BADGE),
        ("App", true) => t("App Skill"),
        ("Repo", false) => t_ctx("Repo", BADGE),
        ("Repo", true) => t("Repo Skill"),
        ("Project", false) => t_ctx("Project", BADGE),
        ("Project", true) => t("Project Skill"),
        ("Personal", false) => t_ctx("Personal", BADGE),
        ("Personal", true) => t("Personal Skill"),
        ("System", false) => t_ctx("System", BADGE),
        ("System", true) => t("System Skill"),
        (_, false) => t_ctx("Provider", BADGE),
        (_, true) => t("Provider Skill"),
    }
}

fn skill_badge(icon: Lucide, label: String, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .ml_auto()
        .flex_none()
        .h(px(18.))
        .min_w(px(18.))
        .px(px(3.))
        .gap_1()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(transparent_black())
        .bg(theme.secondary)
        .text_color(theme.secondary_foreground)
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .child(lucide(icon).size(px(12.)).opacity(0.8))
        .child(label)
}
