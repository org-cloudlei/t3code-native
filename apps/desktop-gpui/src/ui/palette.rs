//! The command palette (`apps/web/src/components/CommandPalette.tsx`, `CommandPaletteContent.tsx`,
//! `CommandPaletteResults.tsx` and `ui/command.tsx`): a virtualized list of the rows
//! `model::palette` ranks, with the web's highlight, submenus and shortcuts.

use super::tracked::tracked;
use super::widgets::{Typography, lucide, project_badge, provider_logo};
use crate::commands;
use crate::i18n::{Rich, t, t_ctx, t_parts, t_with};
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::model::palette::{
    self as model, Action, Catalog, Description, Icon, Item, MessageMatch, Pill, Row,
    Shortcut, Submenu, Target, ThreadLine, ThreadOp, Title,
};
use crate::model::snooze;
use crate::state::{Connection, Page, Route, Stores};
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

/// `max-w-xl` and `max-h-105`.
pub const WIDTH: f32 = 576.;
const MAX_HEIGHT: f32 = 420.;
const INPUT_ROW: f32 = 48.;
const FOOTER: f32 = 41.;
const LIST_PADDING: f32 = 8.;
const SCROLLBAR: f32 = 6.;
const EMPTY_STATE: f32 = 100.;
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(120);

/// `CommandDialogViewport`: the space above and below the popup in a window this size.
pub fn insets(viewport: Size<Pixels>) -> (Pixels, Pixels) {
    let height = f32::from(viewport.height);
    if f32::from(viewport.width) >= 640. {
        let top = (0.25 * height)
            .min(0.9 * height - 420.)
            .max(0.1 * height)
            .max(8.);
        (px(top), px(0.1 * height))
    } else {
        let inset = (0.04 * height).max(16.);
        (px(inset), px(inset))
    }
}

fn row_height(row: &Row) -> f32 {
    match row {
        Row::Label { first: true, .. } => 28.,
        Row::Label { .. } => 34.,
        Row::Item(item, _) => match &item.description {
            Some(Description::Thread(_)) => 50.,
            Some(_) => 48.,
            None => 32.,
        },
    }
}

pub enum PaletteEvent {
    Dismiss,
}

impl EventEmitter<PaletteEvent> for PaletteView {}

#[derive(Default)]
struct MessageSearch {
    query: String,
    matches: Vec<MessageMatch>,
    pending: bool,
    failed: bool,
    task: Option<Task<()>>,
}

pub struct PaletteView {
    stores: Stores,
    input: Entity<InputState>,
    open: bool,
    query: String,
    catalog: Rc<Catalog>,
    catalog_stale: bool,
    /// Pushed submenus, each with the query its parent had.
    views: Vec<(Submenu, String)>,
    rows: Rc<Vec<Row>>,
    /// Enabled item values in row order, which the keyboard walks.
    values: Vec<String>,
    content_height: f32,
    highlighted: Option<String>,
    /// Typing or opening a submenu drops the highlight until the keyboard or pointer moves it.
    cleared: bool,
    list: ListState,
    messages: MessageSearch,
    /// Ranking holds still while the palette is open (`useCommandPaletteThreadItems`).
    now: chrono::DateTime<chrono::Utc>,
    /// Focus moves once the palette has been laid out; an unrendered input cannot take it.
    needs_focus: bool,
    _subscriptions: Vec<Subscription>,
}

impl PaletteView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("Search commands, projects, and threads..."))
        });
        let stale = |this: &mut Self, cx: &mut Context<Self>| {
            if this.open {
                this.catalog_stale = true;
                cx.notify();
            }
        };
        let subscriptions = vec![
            cx.observe(&stores.shell, move |this, _, cx| stale(this, cx)),
            cx.observe(&stores.config, move |this, _, cx| stale(this, cx)),
            cx.observe(&stores.prefs, move |this, _, cx| stale(this, cx)),
            cx.subscribe_in(
                &input,
                window,
                |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let query = state.read(cx).value().to_string();
                        if query != this.query {
                            this.set_query(query, cx);
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        if let Some(item) = this.target() {
                            this.execute(item, window, cx);
                        }
                    }
                    _ => {}
                },
            ),
        ];
        Self {
            stores,
            input,
            open: false,
            query: String::new(),
            catalog: Rc::default(),
            catalog_stale: true,
            views: Vec::new(),
            rows: Rc::default(),
            values: Vec::new(),
            content_height: 0.,
            highlighted: None,
            cleared: false,
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            messages: MessageSearch::default(),
            now: chrono::Utc::now(),
            needs_focus: false,
            _subscriptions: subscriptions,
        }
    }

    /// Opens a fresh session at the root, the first row highlighted.
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.now = chrono::Utc::now();
        self.views.clear();
        self.query.clear();
        self.messages = MessageSearch::default();
        self.highlighted = None;
        self.cleared = false;
        self.set_input("", &t("Search commands, projects, and threads..."), window, cx);
        self.rebuild_catalog(cx);
        self.refresh();
        self.list.scroll_to(ListOffset::default());
        self.needs_focus = true;
        cx.notify();
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.messages.task = None;
        cx.emit(PaletteEvent::Dismiss);
    }

    fn set_input(&self, value: &str, placeholder: &str, window: &mut Window, cx: &mut App) {
        let value = value.to_owned();
        let placeholder = placeholder.to_owned();
        self.input.update(cx, |state, cx| {
            state.set_value(value, window, cx);
            state.set_placeholder(placeholder, window, cx);
        });
    }

    fn rebuild_catalog(&mut self, cx: &App) {
        let shell = &self.stores.shell.read(cx).shell;
        let config = &self.stores.config.read(cx).config;
        let connected = matches!(self.stores.shell.read(cx).connection, Connection::Connected);
        let mut environment = model::Environment::from_config(&config.raw, connected);
        environment.workflows = !super::pages::workflows::environment_ids(&self.stores, cx).is_empty();
        let drivers = config
            .providers
            .iter()
            .map(|p| (p.instance_id.clone(), p.driver.clone()))
            .collect();
        let (active, draft) = match self.stores.nav.read(cx).view() {
            Route::Thread(id) => (Some(id.clone()), None),
            Route::Draft { project_id } => (None, project_id.clone()),
            Route::Settings | Route::Page(_) => (None, None),
        };
        let format = crate::i18n::intl::TimestampFormat::of(&self.stores.prefs.read(cx).prefs);
        let presets = snooze::presets_for(&config.settings, chrono::Local::now(), format);
        let themes = theme::cards(cx);
        let picked = theme::picked(cx);
        let current_theme = picked.owner(picked.appearance).map(str::to_owned);
        let catalog = model::build(&model::Input {
            shell,
            environment: &environment,
            drivers: &drivers,
            active_thread: active.as_deref(),
            draft_project: draft.as_deref(),
            appearance: &self.stores.prefs.read(cx).prefs.theme,
            themes: &themes,
            current_theme: current_theme.as_deref(),
            snooze_presets: &presets,
            now: chrono::Utc::now(),
        });
        // A pushed "New thread in…" follows the projects it lists.
        if let (Some((view, _)), Some(fresh)) = (self.views.first_mut(), &catalog.new_thread_in)
            && view.icon == Lucide::SquarePen
        {
            *view = fresh.clone();
        }
        self.catalog = Rc::new(catalog);
        self.catalog_stale = false;
    }

    fn message_items(&self) -> Vec<Rc<Item>> {
        if self.messages.query != self.query.trim() || self.messages.matches.is_empty() {
            return Vec::new();
        }
        model::message_items(&self.catalog, &self.messages.matches, &self.query, self.now)
    }

    fn refresh(&mut self) {
        let messages = self.message_items();
        let groups = model::filter(&model::Search {
            catalog: &self.catalog,
            view: self.views.last().map(|(view, _)| view),
            query: &self.query,
            messages: &messages,
            now: self.now.timestamp_millis() as f64,
        });
        let rows = model::rows(&groups);
        self.values = rows
            .iter()
            .filter_map(|row| match row {
                Row::Item(item, Some(_)) => Some(item.value.clone()),
                _ => None,
            })
            .collect();
        self.content_height = rows.iter().map(row_height).sum();
        if self
            .highlighted
            .as_ref()
            .is_some_and(|value| !self.values.contains(value))
        {
            self.highlighted = None;
        }
        if self.highlighted.is_none() && !self.cleared {
            self.highlighted = self.values.first().cloned();
        }
        let scroll = self.list.logical_scroll_top();
        self.list.reset(rows.len() + 2);
        if scroll.item_ix < rows.len() + 2 {
            self.list.scroll_to(scroll);
        }
        self.rows = Rc::new(rows);
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        self.highlighted = None;
        self.cleared = true;
        self.search_messages(cx);
        self.refresh();
        self.list.scroll_to(ListOffset::default());
        cx.notify();
    }

    /// `useThreadSearch`: messages need a word of three or more letters, 120ms after typing.
    fn search_messages(&mut self, cx: &mut Context<Self>) {
        let query: String = self.query.trim().chars().take(200).collect();
        let searchable = self.views.is_empty()
            && !query.starts_with('>')
            && query.split_whitespace().any(|w| w.chars().count() >= 3);
        if !searchable {
            self.messages = MessageSearch::default();
            return;
        }
        if query == self.messages.query && !self.messages.pending {
            return;
        }
        self.messages.query = query.clone();
        self.messages.matches.clear();
        self.messages.failed = false;
        self.messages.pending = true;
        let stores = self.stores.clone();
        self.messages.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            // Every connected environment searches its own threads.
            let reply = cx.update(|cx| stores.search_threads(json!({"query": query}), cx));
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.messages.query != query {
                    return;
                }
                this.messages.pending = false;
                match result {
                    Ok(Ok(value)) => {
                        this.messages.matches = value
                            .get("matches")
                            .and_then(Value::as_array)
                            .map(|m| m.iter().filter_map(MessageMatch::parse).collect())
                            .unwrap_or_default();
                    }
                    _ => this.messages.failed = true,
                }
                this.refresh();
                cx.notify();
            });
        }));
    }

    fn item(&self, value: &str) -> Option<Rc<Item>> {
        self.rows.iter().find_map(|row| match row {
            Row::Item(item, Some(_)) if item.value == value => Some(item.clone()),
            _ => None,
        })
    }

    /// What Enter runs: the highlighted row, else the first (`autoHighlight="always"`).
    fn target(&self) -> Option<Rc<Item>> {
        self.highlighted
            .as_deref()
            .or(self.values.first().map(String::as_str))
            .and_then(|value| self.item(value))
    }

    fn row_of(&self, value: &str) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            Row::Item(item, _) => item.value == value,
            Row::Label { .. } => false,
        })
    }

    fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.values.is_empty() {
            return;
        }
        let current = self
            .highlighted
            .as_ref()
            .and_then(|value| self.values.iter().position(|v| v == value));
        let next = match current {
            None if self.cleared || delta > 0 => 0,
            None => self.values.len() - 1,
            Some(index) => (index as isize + delta).rem_euclid(self.values.len() as isize) as usize,
        };
        self.cleared = false;
        self.highlighted = Some(self.values[next].clone());
        if next == 0 {
            self.list.scroll_to(ListOffset::default());
        } else if let Some(row) = self.row_of(&self.values[next]) {
            self.list.scroll_to_reveal_item(row + 1);
        }
        cx.notify();
    }

    fn hover(&mut self, value: &str, cx: &mut Context<Self>) {
        if self.highlighted.as_deref() != Some(value) {
            self.highlighted = Some(value.to_owned());
            self.cleared = false;
            cx.notify();
        }
    }

    fn push(&mut self, view: Submenu, window: &mut Window, cx: &mut Context<Self>) {
        self.views.push((view, std::mem::take(&mut self.query)));
        self.highlighted = None;
        self.cleared = true;
        self.messages = MessageSearch::default();
        self.set_input("", &t("Search..."), window, cx);
        self.refresh();
        self.list.scroll_to(ListOffset::default());
        cx.notify();
    }

    fn pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, parent)) = self.views.pop() else {
            return;
        };
        self.query = parent;
        self.highlighted = None;
        let placeholder = if self.views.is_empty() {
            t("Search commands, projects, and threads...")
        } else {
            t("Search...")
        };
        let query = self.query.clone();
        self.set_input(&query, &placeholder, window, cx);
        self.search_messages(cx);
        self.refresh();
        self.list.scroll_to(ListOffset::default());
        cx.notify();
    }

    fn execute(&mut self, item: Rc<Item>, window: &mut Window, cx: &mut Context<Self>) {
        if item.disabled {
            return;
        }
        let action = match &item.target {
            Target::Submenu(view) => return self.push(view.clone(), window, cx),
            Target::Run(action) => action.clone(),
        };
        self.dismiss(cx);
        self.run(action, window, cx);
    }

    fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let stores = self.stores.clone();
        match action {
            Action::NewThread(project_id) => stores.navigate(Route::Draft { project_id }, cx),
            Action::NewThreadWithoutProject => super::start_without_project(&stores, cx),
            Action::OpenThread(id) => {
                let current =
                    matches!(stores.nav.read(cx).view(), Route::Thread(open) if *open == id);
                let visited_at = stores
                    .shell
                    .read(cx)
                    .shell
                    .thread(&id)
                    .and_then(|t| t.updated_at.clone());
                if let (Some(query), Some(visited_at), false) =
                    (model::pick_query(&self.query), visited_at, current)
                {
                    stores.dispatch(commands::visit_picked(&id, &visited_at, &query));
                }
                stores.navigate(Route::Thread(id), cx);
            }
            Action::OpenProject(project_id) => {
                let shell = &stores.shell.read(cx).shell;
                let now = chrono::Utc::now().timestamp_millis();
                let latest = shell
                    .threads
                    .iter()
                    .filter(|t| t.project_id == project_id)
                    .filter(|t| {
                        !matches!(
                            t.section(now),
                            crate::model::Section::Settled | crate::model::Section::Snoozed
                        )
                    })
                    .max_by_key(|t| {
                        crate::model::timestamp_ms(
                            t.latest_user_message_at
                                .as_deref()
                                .or(t.updated_at.as_deref()),
                        )
                    })
                    .map(|t| t.id.clone());
                stores.navigate(
                    match latest {
                        Some(id) => Route::Thread(id),
                        None => Route::Draft {
                            project_id: Some(project_id),
                        },
                    },
                    cx,
                );
            }
            Action::AddProject => super::add_project(window, cx),
            Action::Settings => stores.navigate(Route::Settings, cx),
            Action::Appearance(preference) => theme::set_mode(preference, cx),
            Action::Theme { id, half } => match (id, half) {
                (Some(id), Some(mode)) => theme::set_half(mode, Some(id), cx),
                (id, _) => theme::set_theme(id, cx),
            },
            Action::Copy { text, notice } => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                if let Some(notice) = notice {
                    stores.notify(notice, None, cx);
                }
            }
            Action::Thread(id, op) => run_thread_op(&stores, id, op, window, cx),
            Action::ProjectPin(project_id, pinned) => {
                let reply = stores.client.call_with_reply(
                    "projects.mutate",
                    commands::set_project_pinned(&project_id, pinned),
                );
                cx.spawn(async move |_, cx| {
                    let error = match reply.recv().await {
                        Ok(Ok(_)) => return,
                        Ok(Err(error)) => error,
                        Err(_) => String::new(),
                    };
                    // `reportProjectFailure`.
                    let title = if pinned {
                        t("Failed to pin project")
                    } else {
                        t("Failed to unpin project")
                    };
                    let toast = crate::state::Toast::error(title).error_description(error);
                    cx.update(|cx| stores.show_toast(toast, cx));
                })
                .detach();
            }
            Action::PullRequests => stores.navigate(Route::Page(Page::PullRequests), cx),
            Action::Issues => stores.navigate(Route::Page(Page::Issues), cx),
            Action::Usage => stores.navigate(Route::Page(Page::Usage), cx),
            Action::Workflows => super::pages::workflows::open(cx),
            Action::FindInThread => {
                super::thread_find::open_shown(cx);
            }
            Action::ThemeEditor => super::settings::theme_editor::toggle(window, cx),
            Action::FilePicker | Action::ProjectSearch => {
                let mode = if matches!(action, Action::FilePicker) {
                    super::right_panel::search::Mode::Files
                } else {
                    super::right_panel::search::Mode::Content
                };
                super::right_panel::search::toggle(
                    mode,
                    Some(super::keys::back_to_palette()),
                    window,
                    cx,
                );
            }
            Action::Unavailable(feature) => stores.notify_error(
                format!("{feature} not available in the native desktop client yet."),
                cx,
            ),
        }
    }

    /// A shortcut pressed inside the palette runs the row that shows it
    /// (`handleKeyDown`); new-thread shortcuts with no such row do nothing.
    fn run_shortcut(&mut self, shortcut: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        if shortcut == Shortcut::Pin {
            if let Some(pin) = self.target().and_then(|item| item.pin.clone()) {
                self.run(Action::ProjectPin(pin.project_id, !pin.pinned), window, cx);
            }
            return;
        }
        let row = self.rows.iter().find_map(|row| match row {
            Row::Item(item, _) if item.shortcut == Some(shortcut) => Some(item.clone()),
            _ => None,
        });
        match (shortcut, row) {
            (Shortcut::Find, _) => {
                if matches!(self.stores.nav.read(cx).view(), Route::Thread(_)) {
                    self.dismiss(cx);
                    super::thread_find::open_from_palette(cx);
                }
            }
            (Shortcut::CopyReference, _) => {
                if let Some(item) = self
                    .catalog
                    .actions
                    .iter()
                    .find(|item| item.shortcut == Some(Shortcut::CopyReference))
                {
                    let item = item.clone();
                    self.execute(item, window, cx);
                }
            }
            (_, Some(item)) => self.execute(item, window, cx),
            (_, None) => {}
        }
    }

    /// `PaletteView.open`'s `OpenChangeTheme`: a row's submenu, or its action, by value.
    pub fn open_item(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.catalog.actions.iter().find(|item| item.value == value).cloned() {
            self.execute(item, window, cx);
        }
    }

    /// Shortcuts pressed inside the palette arrive as their commands' actions (`ui::keys`).
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.modified() {
            return;
        }
        match keystroke.key.as_str() {
            "escape" if !event.is_held => self.dismiss(cx),
            "backspace" if self.query.is_empty() && !self.views.is_empty() && !event.is_held => {
                self.pop(window, cx)
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

fn run_thread_op(stores: &Stores, id: String, op: ThreadOp, window: &mut Window, cx: &mut App) {
    match op {
        ThreadOp::Pin => stores.dispatch(commands::pin(&id)),
        ThreadOp::Unpin => super::sidebar::unpin_undoable(stores, &id, cx),
        ThreadOp::Settle => {
            if let Some(thread) = stores.shell.read(cx).shell.thread(&id).cloned() {
                super::sidebar::park_settle(stores, &thread, cx);
            }
        }
        ThreadOp::Unsettle => stores.dispatch(commands::unsettle(&id)),
        ThreadOp::Snooze(until) => {
            stores.dispatch(commands::snooze(&id, &until));
            stores.undoable(
                crate::state::UndoAction::Snoozed,
                &id,
                vec![commands::unsnooze(&id)],
                cx,
            );
        }
        ThreadOp::Unsnooze => stores.dispatch(commands::unsnooze(&id)),
        ThreadOp::RegenerateTitle => stores.dispatch(commands::regenerate_title(&id)),
        ThreadOp::MarkUnread => stores.dispatch(commands::mark_unread(&id)),
        ThreadOp::AutoSettle(enabled) => stores.dispatch(commands::set_auto_settle(&id, enabled)),
        ThreadOp::Archive => {
            stores.dispatch(commands::archive(&id));
            stores.undoable(
                crate::state::UndoAction::Archived,
                &id,
                vec![commands::unarchive(&id)],
                cx,
            );
        }
        ThreadOp::Delete => {
            if !stores.prefs.read(cx).prefs.confirm_thread_delete {
                stores.dispatch(commands::delete(&id));
                return;
            }
            let title = stores
                .shell
                .read(cx)
                .shell
                .thread(&id)
                .map(|t| t.display_title().to_owned())
                .unwrap_or_default();
            let stores = stores.clone();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let stores = stores.clone();
                let id = id.clone();
                alert
                    .title(t_with("Delete thread \"{title}\"?", &[("title", &title)]))
                    .description(t("This permanently clears conversation history for this thread."))
                    .show_cancel(true)
                    .ok_text(t_ctx("Delete", "verb, delete the thread"))
                    .on_ok(move |_, _, _| {
                        stores.dispatch(commands::delete(&id));
                        true
                    })
            });
        }
    }
}

fn byte_ranges(text: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    let offsets: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    ranges
        .iter()
        .filter_map(|r| Some(*offsets.get(r.start)?..*offsets.get(r.end)?))
        .collect()
}

/// `SearchMatchHintLine` and `ThreadSearchMatchExcerpt`: a colored lead-in, then `text` with
/// each range in semibold foreground (`HighlightedSearchText`).
fn lead_in_text(
    lead: &str,
    lead_color: Hsla,
    text: &str,
    ranges: &[Range<usize>],
    cx: &App,
) -> StyledText {
    let offset = lead.len() + 1;
    let strong = HighlightStyle {
        color: Some(cx.theme().foreground),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let lead_style = HighlightStyle {
        color: Some(lead_color),
        ..Default::default()
    };
    StyledText::new(format!("{lead} {text}")).with_highlights(
        std::iter::once((0..lead.len(), lead_style)).chain(
            byte_ranges(text, ranges)
                .into_iter()
                .map(|r| (r.start + offset..r.end + offset, strong)),
        ),
    )
}

/// `searchMatchHintLabel`: [`Hint::label`](crate::model::palette_search::Hint) is its English source.
fn hint_label(label: &str) -> String {
    match label {
        "PR" => t_ctx("PR", "abbreviation of pull request"),
        "Branch" => t("Branch"),
        "Project" => t("Project"),
        "Environment" => t("Environment"),
        "ID or link" => t("ID or link"),
        other => other.to_owned(),
    }
}

fn meta_dot(cx: &App) -> Div {

    div()
        .flex_none()
        .text_color(cx.theme().muted_foreground.opacity(0.5))
        .child("·")
}

/// `ThreadStatusLabel` with `ThreadRowLeadingStatus`'s colors; the dot holds still.
fn render_pill(pill: Pill, cx: &App) -> Div {
    let dark = cx.theme().is_dark();
    let hex = |value: u32, alpha: f32| -> Hsla { Hsla::from(rgb(value)).opacity(alpha) };
    let (text, dot) = match (pill, dark) {
        (Pill::Approval, false) => (hex(0xe17100, 1.), hex(0xfe9a00, 1.)),
        (Pill::Approval, true) => (hex(0xffd230, 0.9), hex(0xffd230, 0.9)),
        (Pill::Input, false) => (hex(0x4f39f6, 1.), hex(0x625fff, 1.)),
        (Pill::Input, true) => (hex(0xa3b3ff, 0.9), hex(0xa3b3ff, 0.9)),
        (Pill::Guest, false) => (hex(0xc800de, 1.), hex(0xe12afb, 1.)),
        (Pill::Guest, true) => (hex(0xf4a8ff, 1.), hex(0xe12afb, 1.)),
        (Pill::Working | Pill::Connecting, false) => (hex(0x0084d1, 1.), hex(0x00a6f4, 1.)),
        (Pill::Working | Pill::Connecting, true) => (hex(0x74d4ff, 0.8), hex(0x74d4ff, 0.8)),
        (Pill::Waiting, _) => {
            let muted = theme::extra(cx).sidebar_muted;
            (muted, muted)
        }
        (Pill::Failed, false) => (hex(0xe7000b, 1.), hex(0xfb2c36, 1.)),
        (Pill::Failed, true) => (hex(0xffa2a2, 0.9), hex(0xffa2a2, 0.9)),
        (Pill::Completed, false) => (hex(0x009966, 1.), hex(0x00bc7d, 1.)),
        (Pill::Completed, true) => (hex(0x5ee9b5, 0.9), hex(0x5ee9b5, 0.9)),
    };
    h_flex()
        .flex_none()
        .gap_1()
        .tw(10., 14.)
        .text_color(text)
        .child(div().size(px(6.)).rounded_full().bg(dot))
        .child(pill.label())
}

/// `ThreadCommandSubtitle`.
fn render_thread_line(line: &ThreadLine, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground.opacity(0.7);
    let mut row = h_flex().min_w_0().gap_1().tw_xs().text_color(muted);
    let mut first = true;
    if let Some(project) = &line.project {
        row = row.child(
            h_flex()
                .min_w_0()
                .gap_1()
                .child(project_badge(project, 12., cx))
                .child(div().min_w_0().truncate().child(project.clone()))
                .child(meta_dot(cx))
                .child(div().flex_none().child(line.environment.clone())),
        );
        first = false;
    }
    if let Some(branch) = &line.branch {
        if !first {
            row = row.child(meta_dot(cx));
        }
        row = row.child(
            h_flex()
                .min_w_0()
                .gap_1()
                .child(
                    lucide(if line.worktree {
                        Lucide::FolderGit2
                    } else {
                        Lucide::Folder
                    })
                    .size(px(12.))
                    .flex_none()
                    .text_color(muted),
                )
                .child(div().min_w_0().truncate().child(branch.clone())),
        );
        first = false;
    }
    if let Some(driver) = &line.driver {
        if !first {
            row = row.child(meta_dot(cx));
        }
        row = row.child(
            div()
                .flex_none()
                .opacity(0.7)
                .child(provider_logo(driver, 12., cx)),
        );
        first = false;
    }
    if line.current {
        if !first {
            row = row.child(meta_dot(cx));
        }
        row = row.child(div().flex_none().child(t("Current thread")));
    }
    row
}

fn render_description(item: &Item, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    let muted = theme.muted_foreground.opacity(0.7);
    let line = || div().h(px(16.)).min_w_0().tw_xs();
    match item.description.as_ref() {
        Some(Description::Text(text)) => line()
            .truncate()
            .text_color(muted)
            .child(text.clone())
            .into_any_element(),
        // `ThreadCommandSubtitle` lays out 18px tall, its text on the top 16px.
        Some(Description::Thread(thread)) => div()
            .h(px(18.))
            .min_w_0()
            .child(render_thread_line(thread, cx).h(px(16.)))
            .into_any_element(),
        Some(Description::Project {
            current,
            location,
            root,
        }) => h_flex()
            .h(px(16.))
            .min_w_0()
            .gap_1()
            .tw_xs()
            .text_color(muted)
            .when(*current, |row| {
                row.child(div().flex_none().child(t_jsx_ctx("Current", "this project is the current one")))
                    .child(meta_dot(cx))
            })
            .child(div().flex_none().child(location.clone()))
            .child(meta_dot(cx))
            .child(div().flex_1().min_w_0().truncate().child(root.clone()))
            .into_any_element(),
        Some(Description::Hint(hint)) => line()
            .truncate()
            .text_color(theme.muted_foreground.opacity(0.85))
            .child(lead_in_text(
                &t_with("{label}:", &[("label", &hint_label(hint.label))]),
                muted,
                &hint.text,
                &hint.ranges,
                cx,
            ))
            .into_any_element(),
        Some(Description::Message {
            user,
            snippet,
            ranges,
        }) => line()
            .truncate()
            .text_color(theme.muted_foreground.opacity(0.85))
            .child(lead_in_text(
                &if *user { t_jsx("You:") } else { t_jsx("Agent:") },
                if *user {
                    extra.info_foreground
                } else {
                    extra.success_foreground
                },
                snippet,
                ranges,
                cx,
            ))
            .into_any_element(),
        None => div().into_any_element(),
    }
}

fn render_icon(icon: &Icon, cx: &App) -> Div {
    let slot = div()
        .h(px(20.))
        .pt(px(2.))
        .flex_none()
        .flex()
        .items_center();
    match icon {
        Icon::None => slot,
        Icon::Lucide(icon) => slot.child(
            lucide(*icon)
                .size(px(16.))
                .text_color(theme::extra(cx).icon_muted),
        ),
        Icon::Project(name) => slot.child(project_badge(name, 16., cx)),
    }
}

fn render_title(item: &Item) -> AnyElement {
    match &item.title {
        Title::Plain(text) => div()
            .min_w_0()
            .truncate()
            .child(text.clone())
            .into_any_element(),
        Title::NewThreadIn(project) => {
            // The project is the message's `<span>`, wherever the language puts it.
            let mut text = String::new();
            let mut bold = 0..0;
            for part in t_parts("New thread in <span>{2}</span>") {
                match part {
                    Rich::Text(s) => text.push_str(&s),
                    Rich::Value(_) => text.push_str(project),
                    Rich::Element { children, .. } => {
                        let start = text.len();
                        for child in children {
                            match child {
                                Rich::Text(s) => text.push_str(&s),
                                _ => text.push_str(project),
                            }
                        }
                        bold = start..text.len();
                    }
                }
            }
            div()
                .min_w_0()
                .truncate()
                .child(StyledText::new(text).with_highlights([(
                    bold,
                    HighlightStyle {
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    },
                )]))
                .into_any_element()
        }
    }
}

impl PaletteView {
    fn render_item(
        &self,
        item: Rc<Item>,
        place: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let active = place.is_some() && self.highlighted.as_deref() == Some(item.value.as_str());
        let target = self.target().is_some_and(|t| t.value == item.value);
        let height = row_height(&Row::Item(item.clone(), place));
        let rules = super::keys::rules(cx);
        let title_line = h_flex()
            .min_w_0()
            .gap_1p5()
            .tw_sm()
            .text_color(theme.foreground)
            .children(item.status.map(|pill| render_pill(pill, cx)))
            .child(render_title(&item))
            .when_some(
                item.subject
                    .as_ref()
                    .filter(|_| {
                        matches!(
                            item.description,
                            Some(Description::Hint(_) | Description::Message { .. })
                        )
                    })
                    .and_then(|s| s.project_title.clone()),
                |line, project| {
                    line.child(
                        div()
                            .flex_none()
                            .max_w(relative(0.45))
                            .truncate()
                            .tw_xs()
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child(project),
                    )
                },
            );
        let content = if item.description.is_some() {
            v_flex()
                .flex_1()
                .min_w_0()
                .child(title_line)
                .child(render_description(&item, cx))
        } else {
            v_flex().flex_1().min_w_0().child(title_line)
        };
        let row = h_flex()
            .id(SharedString::from(format!("palette-item-{}", item.value)))
            .h(px(height))
            .px_2()
            .py_1p5()
            .gap_2()
            .rounded(px(4.))
            .when(active, |row| {
                row.bg(theme.accent).text_color(theme.accent_foreground)
            })
            .child(render_icon(&item.icon, cx).self_start())
            .child(content)
            .when_some(item.trailing.clone(), |row, text| {
                row.child(
                    div()
                        .flex_none()
                        .tw_xs()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(text),
                )
            })
            .when(!item.swatches.is_empty(), |row| {
                row.child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .children(item.swatches.iter().map(|(mode, preview)| {
                            super::theme_swatch::circle(preview, *mode, 12., false, cx)
                        })),
                )
            })
            .when_some(item.pin.clone(), |row, pin| {
                let visible = pin.pinned || target;
                let action = if pin.pinned {
                    t_with("Unpin {name}", &[("name", &pin.name)])
                } else {
                    t_with("Pin {name}", &[("name", &pin.name)])
                };
                let tooltip = match Shortcut::Pin.label(&rules, super::keys::MAC) {
                    Some(shortcut) => t_with("{action} ({shortcut})", &[("action", &action), ("shortcut", &shortcut)]),
                    None => action,
                };
                row.child(
                    div()
                        .id(SharedString::from(format!(
                            "palette-pin-{}",
                            pin.project_id
                        )))
                        .ml_auto()
                        .size(px(24.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .when(!visible, |b| b.opacity(0.))
                        .text_color(theme.muted_foreground)
                        .hover(|b| b.bg(theme.accent))
                        .tooltip(super::widgets::tip(tooltip))
                        .child(
                            lucide(Lucide::Pin)
                                .size(px(14.))
                                .text_color(theme.muted_foreground),
                        )
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.run(
                                Action::ProjectPin(pin.project_id.clone(), !pin.pinned),
                                window,
                                cx,
                            );
                        })),
                )
            })
            .when_some(item.timestamp.clone(), |row, time| {
                row.child(
                    div()
                        .flex_none()
                        .min_w(px(48.))
                        .text_right()
                        .tw_xs()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(time),
                )
            })
            .when_some(
                item.shortcut.and_then(|s| s.label(&rules, super::keys::MAC)),
                |row, shortcut| {
                row.child(
                    div()
                        .flex_none()
                        .ml_auto()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(extra.secondary_label)
                        .child(tracked(shortcut, 0.1)),
                )
            })
            .when(item.is_submenu(), |row| {
                row.child(
                    lucide(Lucide::ChevronRight)
                        .size(px(16.))
                        .flex_none()
                        .ml_auto()
                        .mr(px(-2.))
                        .text_color(theme.muted_foreground.opacity(0.7)),
                )
            });
        let row = if place.is_some() {
            let value = item.value.clone();
            let run = item.clone();
            row.cursor_pointer()
                .on_mouse_move(cx.listener(move |this, _, _, cx| this.hover(&value, cx)))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.execute(run.clone(), window, cx)),
                )
        } else {
            row.opacity(0.64)
        };
        div().px_2().child(row).into_any_element()
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = index.checked_sub(1).and_then(|i| self.rows.get(i)).cloned() else {
            return div().h(px(LIST_PADDING)).into_any_element();
        };
        match row {
            Row::Label { label, first } => div()
                .px_2()
                .when(!first, |d| d.pt_1p5())
                .child(
                    div()
                        .h(px(28.))
                        .px_2()
                        .py_1p5()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .into_any_element(),
            Row::Item(item, place) => self.render_item(item, place, cx),
        }
    }

    fn render_footer(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let kbd = |content: AnyElement| {
            div()
                .h(px(20.))
                .min_w(px(20.))
                .px_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .bg(theme.foreground.opacity(0.08))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(content)
        };
        let key = |text: &'static str| kbd(text.into_any_element());
        let arrow = |icon: Lucide| {
            kbd(lucide(icon)
                .size(px(12.))
                .text_color(theme.foreground)
                .into_any_element())
        };
        let group = |keys: Vec<Div>, label: String| h_flex().gap_1().children(keys).child(label);
        let submenu = !self.views.is_empty();
        h_flex()
            .h(px(FOOTER))
            .flex_none()
            .justify_between()
            .gap_2()
            .px_4()
            .border_t_1()
            .border_color(theme.foreground.opacity(0.07))
            .bg(theme.foreground.opacity(0.025))
            .rounded_b(px(15.))
            .tw_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_3()
                    .child(group(
                        vec![arrow(Lucide::ArrowUp), arrow(Lucide::ArrowDown)],
                        t_jsx("Navigate"),
                    ))
                    .child(group(vec![key("Enter")], t("Select")))
                    .when(submenu, |g| g.child(group(vec![key("Backspace")], t_jsx("Back"))))
                    .child(group(vec![key("Esc")], t_jsx("Close"))),
            )
            .when(self.messages.pending, |footer| {
                footer.child(
                    div()
                        .tw_xs()
                        .font_weight(FontWeight::NORMAL)
                        .child(t_jsx("Searching messages…")),
                )
            })
    }

    fn empty_message(&self) -> String {
        if self.messages.pending {
            t("Searching thread messages…")
        } else if self.messages.failed {
            t("Couldn't search thread messages.")
        } else if self.query.starts_with('>') {
            t_jsx("No matching actions.")
        } else {
            t_jsx("No matching commands, projects, or threads.")
        }
    }

}

impl Focusable for PaletteView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for PaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_focus {
            self.needs_focus = false;
            let input = self.input.clone();
            window.on_next_frame(move |window, cx| {
                input.update(cx, |state, cx| state.focus(window, cx))
            });
        }
        if self.open && self.catalog_stale {
            self.rebuild_catalog(cx);
            self.refresh();
        }
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let dark = theme.is_dark();
        let viewport = window.viewport_size();
        let (top, bottom) = insets(viewport);
        let popup_max = MAX_HEIGHT.min(f32::from(viewport.height - top - bottom));
        let panel_max = (popup_max - INPUT_ROW - FOOTER - 2.)
            .min(448f32.min(0.7 * f32::from(viewport.height)))
            .max(0.);
        let empty = self.rows.is_empty();
        let content = self.content_height + 2. * LIST_PADDING;
        let panel_height = if empty {
            EMPTY_STATE.min(panel_max)
        } else {
            content.min(panel_max)
        };
        let overflows = !empty && content > panel_max;
        let view = cx.entity().downgrade();
        let panel = if empty {
            div()
                .h(px(panel_height))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(self.empty_message())
                .into_any_element()
        } else {
            div()
                .relative()
                .h(px(panel_height))
                .flex_none()
                .child(
                    list(self.list.clone(), move |index, _, cx| {
                        view.upgrade()
                            .map(|view| view.update(cx, |this, cx| this.render_row(index, cx)))
                            .unwrap_or_else(|| div().into_any_element())
                    })
                    .size_full()
                    .when(overflows, |list| list.pr(px(SCROLLBAR))),
                )
                .when(overflows, |panel| {
                    panel.child(
                        div()
                            .absolute()
                            .top(px(LIST_PADDING))
                            .bottom(px(LIST_PADDING))
                            .left_0()
                            .right_0()
                            .child(super::widgets::scrollbar(
                                "palette-scrollbar",
                                &self.list,
                                cx,
                            )),
                    )
                })
                .into_any_element()
        };
        let submenu = !self.views.is_empty();
        let addon = if submenu {
            div()
                .id("palette-back")
                .cursor_pointer()
                .child(
                    lucide(Lucide::ArrowLeft)
                        .size(px(16.))
                        .text_color(theme.foreground),
                )
                .on_click(cx.listener(|this, _, window, cx| this.pop(window, cx)))
                .into_any_element()
        } else {
            lucide(Lucide::Search)
                .size(px(16.))
                .text_color(extra.icon_muted)
                .opacity(0.8)
                .into_any_element()
        };
        let shadow = if dark {
            vec![
                BoxShadow {
                    color: hsla(0., 0., 1., 0.04),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(0.),
                    spread_radius: px(0.),
                    inset: true,
                },
                BoxShadow {
                    color: hsla(0., 0., 0., 0.9),
                    offset: point(px(0.), px(24.)),
                    blur_radius: px(72.),
                    spread_radius: px(-20.),
                    inset: false,
                },
            ]
        } else {
            vec![BoxShadow {
                color: hsla(0., 0., 0., 0.65),
                offset: point(px(0.), px(24.)),
                blur_radius: px(64.),
                spread_radius: px(-24.),
                inset: false,
            }]
        };
        v_flex()
            .id("command-palette")
            // Read by the undo interceptor, which leaves the open palette alone.
            .key_context("CommandPalette")
            .w(px(WIDTH.min(f32::from(viewport.width) - 32.)))
            .rounded(px(16.))
            .border_1()
            .border_color(if dark {
                white().opacity(0.08)
            } else {
                theme.foreground.opacity(0.1)
            })
            .map(|d| super::popup::dialog_glass(d, cx))
            .shadow(shadow)
            .text_color(theme.foreground)
            .on_key_down(cx.listener(Self::on_key))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_highlight(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_highlight(1, cx);
                cx.stop_propagation();
            }))
            .on_action(
                cx.listener(|this, _: &super::NewThreadInProject, window, cx| {
                    this.run_shortcut(Shortcut::NewLocal, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &super::NewThreadWithoutProject, window, cx| {
                    this.run_shortcut(Shortcut::NewWithoutProject, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &super::CopyThreadReference, window, cx| {
                    this.run_shortcut(Shortcut::CopyReference, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &super::PinThread, window, cx| {
                this.run_shortcut(Shortcut::Pin, window, cx)
            }))
            .on_action(cx.listener(|_, _: &super::NewThread, _, _| {}))
            // `isJump`: a jump runs the row showing it, and never reaches the sidebar.
            .on_action(cx.listener(|this, jump: &super::keys::ThreadJump, window, cx| {
                if let Ok(n) = u8::try_from(jump.index + 1) {
                    this.run_shortcut(Shortcut::Jump(n), window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &super::keys::ChatFind, window, cx| {
                this.run_shortcut(Shortcut::Find, window, cx)
            }))
            .child(
                div().h(px(INPUT_ROW)).flex_none().px_2().py_1p5().child(
                    div()
                        .relative()
                        .h(px(36.))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(10.))
                                .flex()
                                .items_center()
                                .child(addon),
                        )
                        .child(
                            div().absolute().inset_0().left(px(33.)).child(
                                Input::new(&self.input)
                                    .appearance(false)
                                    .p_0()
                                    .pr(px(11.))
                                    .h(px(36.))
                                    .tw(14., 20.),
                            ),
                        ),
                ),
            )
            .child(panel)
            .child(self.render_footer(cx))
    }
}
