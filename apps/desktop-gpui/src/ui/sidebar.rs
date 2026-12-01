//! The thread sidebar: `apps/web/src/components/Sidebar.tsx`, `sidebar/SidebarChrome.tsx`,
//! `sidebar/SidebarThreadHeader.tsx` and `sidebar/SidebarThreadRow.tsx`.

mod bulk;
mod drag;
mod list;
mod logic;
pub(crate) mod card_lines;
mod row;
mod tree;

pub use drag::ThreadDrag;

use super::dialog::Confirm;
use super::thread_menu::{self, Choice, MenuState, Supports, ThreadMenu};
use super::tracked::{TIGHT, tracked};
use super::widgets::Typography;
use super::widgets::{icon_button, lucide, project_badge, provider_logo, tip};
use crate::commands;
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::i18n::t_jsx;
use crate::model::shell::Project;
use crate::model::snooze;
use crate::model::{RowStatus, Section, ThreadShell, relative_time};
use crate::state::{Route, Stores, Toast, UndoAction, undo_plan};
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub const SIDEBAR_WIDTH: f32 = 256.;
pub const SIDEBAR_MIN: f32 = 208.;
/// `SETTLED_TAIL_INITIAL_COUNT` / `SETTLED_TAIL_PAGE_COUNT`.
const SETTLED_INITIAL: usize = 10;
const SETTLED_PAGE: usize = 25;

/// What rows read from the stores, copied out so rendering can borrow the view mutably.
struct RowContext {
    drivers: std::collections::HashMap<String, String>,
    projects: std::collections::HashMap<String, String>,
    environment: String,
    /// Each environment's label and machine icon, for the row that names where it runs.
    environments: std::collections::HashMap<crate::environment::EnvId, (String, Lucide)>,
    /// `hostPressureCulprit`: threads among the heaviest agents on a strained machine.
    culprits: std::collections::HashSet<String>,
    /// `sidebarRowLayout`, resolved once per render.
    layout: crate::model::row_layout::Layout,
}

impl RowContext {
    /// `environmentLabelById.get(thread.environmentId)`.
    fn environment_of(&self, thread: &ThreadShell) -> String {
        self.environments
            .get(&thread.environment_id)
            .map(|(label, _)| label.clone())
            .unwrap_or_else(|| self.environment.clone())
    }

    /// `EnvironmentMachineIcon` for the thread's machine.
    fn machine_of(&self, thread: &ThreadShell) -> Lucide {
        self.environments
            .get(&thread.environment_id)
            .map_or(Lucide::Server, |(_, icon)| *icon)
    }
}

struct SearchMatch {
    thread_id: String,
    snippet: String,
}

/// What the sidebar asks of the window: a dialog over everything, or a Settings page.
pub enum SidebarEvent {
    /// `requestCustomSnooze`: the dialog hands its time to the sidebar, which snoozes and moves on.
    CustomSnooze(super::snooze_dialog::SnoozePick),
    Confirm(Confirm),
    /// "Project settings": that project's page on Settings > Projects.
    ProjectSettings(String),
    /// Files dropped on a row: open its thread and attach them to the composer
    /// (`handleThreadFileDrop`).
    DropFiles {
        thread_id: String,
        paths: Vec<std::path::PathBuf>,
    },
    /// A thread opened from the list: the keyboard moves on to its composer
    /// (`useFocusComposerOnThreadOpen`).
    FocusComposer,
}

impl EventEmitter<SidebarEvent> for SidebarView {}

/// `resolveSidebarProjectScopeKeys`: the scoped projects that still exist unarchived. A scope
/// left with none reads as every project, while the stored scope keeps waiting for its projects.
pub fn resolve_scope(scope: &[String], projects: &[Project]) -> Vec<String> {
    scope
        .iter()
        .filter(|id| {
            projects
                .iter()
                .any(|p| p.id == **id && p.archived_at.is_none())
        })
        .cloned()
        .collect()
}

/// The projects a scope can pick, most recently active first (`sidebarProjectSortOrder`
/// `updated_at`), filtered by the picker's search.
fn scope_choices(projects: &[Project], threads: &[ThreadShell], query: &str) -> Vec<Project> {
    let needle = query.trim().to_lowercase();
    let ms = |at: Option<&str>| {
        at.and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp_millis())
    };
    let mut choices: Vec<(i64, Project)> = projects
        .iter()
        .filter(|p| p.archived_at.is_none())
        .filter(|p| needle.is_empty() || p.title.to_lowercase().contains(&needle))
        .map(|project| {
            let latest = threads
                .iter()
                .filter(|t| t.project_id == project.id)
                .filter_map(|t| {
                    ms(t.latest_user_message_at
                        .as_deref()
                        .or(t.updated_at.as_deref())
                        .or(t.created_at.as_deref()))
                })
                .max()
                .or_else(|| ms(project.updated_at.as_deref().or(project.created_at.as_deref())))
                .unwrap_or(i64::MIN);
            (latest, project.clone())
        })
        .collect();
    choices.sort_by(|(a, pa), (b, pb)| b.cmp(a).then_with(|| pa.title.cmp(&pb.title)));
    choices.into_iter().map(|(_, project)| project).collect()
}

pub struct SidebarView {
    stores: Stores,
    search: Entity<InputState>,
    query: String,
    matches: Vec<SearchMatch>,
    searching: bool,
    search_failed: bool,
    search_task: Option<Task<()>>,
    expanded_shelves: HashSet<Section>,
    settled_visible: usize,
    loading_older: bool,
    renaming: Option<(String, Entity<InputState>)>,
    backdrop: Option<(super::stage::CacheKey, Arc<Image>)>,
    scroll: ScrollHandle,
    /// Receives the window's focus when a menu opens over nothing focused, so the menu's
    /// action still reaches the workspace.
    focus: FocusHandle,
    scope_search: Entity<InputState>,
    scope_query: String,
    /// A thread the route opened that the scope may hide, until the shell lists it.
    reveal: Option<String>,
    /// `ThreadHoverCard` on the shared tooltip: the row whose card shows, and the one waiting
    /// out the open delay.
    hover_card: Option<String>,
    hover_pending: Option<String>,
    hover_task: Option<Task<()>>,
    hover_closed_at: Option<std::time::Instant>,
    /// The rows picked with mod-click and shift-click.
    selection: logic::Selection,
    /// The threads the selection's menu acts on, as they were when it opened.
    bulk_menu: Vec<String>,
    /// The rendered rows, top to bottom, which shift-click selects across.
    last_ordered: Vec<String>,
    press: Option<drag::Press>,
    drag: Option<drag::Drag>,
    sweep: Option<drag::Sweep>,
    autoscroll: Option<Task<()>>,
    /// A dropped row held where it landed until the server places it.
    held: Option<logic::HeldDrop>,
    held_timeout: Option<Task<()>>,
    frame: list::FrameCell,
    /// The row files are dragged over.
    file_over: Option<String>,
    /// Open folders listing all their threads past the preview.
    show_all_folders: HashSet<String>,
    hovered_folder: Option<String>,
    jump_hints: bool,
    jump_task: Option<Task<()>>,
    /// Keyboard focus among the list's rows.
    tree: tree::Tree,
    /// `useNowMinute`: row times, and sections that change with the clock, refresh each minute.
    _minute: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl SidebarView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let search = cx.new(|cx| InputState::new(window, cx));
        let scope_search = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.observe(&stores.shell, |this, _, cx| {
                this.reveal_route(cx);
                this.release_held(cx);
                cx.notify()
            }),
            cx.observe(&stores.nav, |this, nav, cx| {
                this.reveal = match &nav.read(cx).route {
                    Route::Thread(id) => Some(id.clone()),
                    _ => None,
                };
                this.reveal_route(cx);
                cx.notify()
            }),
            cx.subscribe(&scope_search, |this, state, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.scope_query = state.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            cx.observe(&stores.environments, |_, _, cx| cx.notify()),
            cx.observe(&stores.prefs, |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.cancel_gesture(window, cx);
                    this.hide_jump_hints(cx);
                }
            }),
            cx.subscribe_in(
                &search,
                window,
                |this, state, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => {
                        let query = state.read(cx).value().to_string();
                        this.set_query(query, cx);
                    }
                    InputEvent::PressEnter { .. } => {
                        if let Some(first) = this.search_results(cx).first().cloned() {
                            this.open(first, cx);
                        }
                    }
                    _ => {}
                },
            ),
        ];
        Self::register_jumps(cx);
        let mut subscriptions = subscriptions;
        let tree = tree::Tree::new(cx);
        // Rings follow the keyboard; the cached list repaints when focus enters or leaves it.
        subscriptions.push(cx.on_focus_in(&tree.list, window, |_, _, cx| cx.notify()));
        subscriptions.push(cx.on_focus_out(&tree.list, window, |_, _, _, cx| cx.notify()));
        let view = cx.entity().downgrade();
        subscriptions.push(cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key != "escape" || event.keystroke.modifiers.modified() {
                return;
            }
            let handled = view
                .update(cx, |this, cx| this.escape(window, cx))
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        }));
        Self {
            stores,
            search,
            query: String::new(),
            matches: Vec::new(),
            searching: false,
            search_failed: false,
            search_task: None,
            expanded_shelves: HashSet::new(),
            settled_visible: SETTLED_INITIAL,
            loading_older: false,
            renaming: None,
            backdrop: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            scope_search,
            scope_query: String::new(),
            reveal: None,
            hover_card: None,
            hover_pending: None,
            hover_task: None,
            hover_closed_at: None,
            selection: logic::Selection::default(),
            bulk_menu: Vec::new(),
            last_ordered: Vec::new(),
            press: None,
            drag: None,
            sweep: None,
            autoscroll: None,
            held: None,
            held_timeout: None,
            frame: Default::default(),
            file_over: None,
            show_all_folders: HashSet::new(),
            hovered_folder: None,
            jump_hints: false,
            jump_task: None,
            tree,
            _minute: cx.spawn(async move |this, cx| {
                loop {
                    let ms = 60_000 - chrono::Utc::now().timestamp_millis().rem_euclid(60_000);
                    cx.background_executor()
                        .timer(Duration::from_millis(ms as u64 + 5))
                        .await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
            _subscriptions: subscriptions,
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |state, cx| state.focus(window, cx));
    }

    /// `navigateToThread`: opening a thread ends the selection.
    fn open(&mut self, thread_id: String, cx: &mut Context<Self>) {
        self.close_hover_card(cx);
        if self.selection.clear() {
            cx.notify();
        }
        self.stores.navigate(Route::Thread(thread_id), cx);
        cx.emit(SidebarEvent::FocusComposer);
    }

    /// `SharedTooltipProvider`: opens after 600ms, at once while a card shows or just closed, and
    /// closes 100ms after the pointer leaves.
    fn hover_row(&mut self, thread_id: &str, hovered: bool, cx: &mut Context<Self>) {
        const OPEN_DELAY: Duration = Duration::from_millis(600);
        const REOPEN_WINDOW: Duration = Duration::from_millis(400);
        const CLOSE_GRACE: Duration = Duration::from_millis(100);
        if hovered {
            if self.renaming.is_some() {
                return;
            }
            let reopen = self
                .hover_closed_at
                .is_some_and(|at| at.elapsed() < REOPEN_WINDOW);
            if self.hover_card.is_some() || reopen {
                self.hover_task = None;
                self.hover_pending = None;
                self.hover_card = Some(thread_id.to_owned());
                cx.notify();
                return;
            }
            self.hover_pending = Some(thread_id.to_owned());
            self.hover_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(OPEN_DELAY).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(id) = this.hover_pending.take() {
                        this.hover_card = Some(id);
                        cx.notify();
                    }
                });
            }));
        } else if self.hover_pending.as_deref() == Some(thread_id) {
            self.hover_pending = None;
            self.hover_task = None;
        } else if self.hover_card.as_deref() == Some(thread_id) {
            self.hover_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CLOSE_GRACE).await;
                let _ = this.update(cx, |this, cx| this.close_hover_card(cx));
            }));
        }
    }

    fn close_hover_card(&mut self, cx: &mut Context<Self>) {
        self.hover_pending = None;
        self.hover_task = None;
        if self.hover_card.take().is_some() {
            self.hover_closed_at = Some(std::time::Instant::now());
            cx.notify();
        }
    }

    /// The card's footer: the thread's pull requests, once its environment's server config
    /// arrived (`useSupportsMultiplePullRequests`).
    fn hover_card_pull_requests(&self, thread: &ThreadShell, environment: &crate::environment::EnvId, cx: &App) -> Option<Div> {
        let loaded = !self.stores.config_for(environment, cx).read(cx).config.raw.is_null();
        let list = super::pull_request::mini_list::render(thread, cx).filter(|_| loaded)?;
        let theme = cx.theme();
        Some(
            div()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .pt_2()
                .pl(px(2.))
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(list),
        )
    }

    /// `SidebarThreadTooltip` in a glass `ThreadHoverCard`, 4px right of the row.
    fn render_hover_card(&self, thread: &ThreadShell, project: &str, cx: &App) -> AnyElement {
        use crate::model::host_pressure as hp;
        let theme = cx.theme();
        let extra = theme::extra(cx);
        let config = &self.stores.config.read(cx).config;
        let muted = theme.muted_foreground;
        let soft = theme.foreground.opacity(0.75);
        let line = |icon: AnyElement, label: SharedString, color: Hsla| {
            h_flex()
                .min_w_0()
                .h(px(16.))
                .gap_2()
                .child(div().flex_none().size_3().text_color(muted).child(icon))
                .child(div().min_w_0().truncate().text_color(color).child(label))
        };
        let icon = |name: Lucide| lucide(name).size(px(12.)).into_any_element();
        let mut rows = v_flex().gap(px(6.)).pl(px(2.)).tw(12., 16.).text_color(muted);
        if !project.is_empty() {
            rows = rows.child(line(
                project_badge(project, 12., cx).into_any_element(),
                project.to_owned().into(),
                soft,
            ));
        }
        let environment = self.stores.thread_env(&thread.id, cx);
        let (label, machine) = self
            .stores
            .environment_view(&environment, cx)
            .map(|view| (view.label.clone(), view.machine_icon()))
            .unwrap_or_else(|| (config.environment_label(), Lucide::Server));
        rows = rows.child(line(icon(machine), label.into(), soft));
        if let Some(branch) = thread.branch.as_deref().filter(|b| !b.is_empty()) {
            rows = rows.child(line(icon(Lucide::GitBranch), branch.to_owned().into(), muted));
        }
        if let Some(path) = thread.worktree_path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            let normalized = path.replace('\\', "/");
            let last = normalized.trim_end_matches('/').rsplit('/').next().unwrap_or("").trim();
            let shown = if last.is_empty() { path } else { last };
            rows = rows.child(line(icon(Lucide::FolderGit2), shown.to_owned().into(), muted));
        }
        if let Some(pressure) = config.host_pressure.as_ref().filter(|p| hp::is_culprit(Some(p), &thread.id)) {
            let by_cpu = hp::ranked_by_cpu(pressure);
            let agent = pressure
                .get("heaviestAgents")
                .and_then(Value::as_array)
                .and_then(|agents| {
                    agents
                        .iter()
                        .find(|a| a.get("threadId").and_then(Value::as_str) == Some(&thread.id))
                })
                .cloned()
                .unwrap_or(Value::Null);
            let usage = hp::agent_usage(&agent, by_cpu);
            let note = if by_cpu {
                t_with("Using {usage} while this machine is overloaded. Stopping it helps the rest.", &[("usage", &usage)])
            } else {
                t_with("Using {usage} while memory is slowing agents down. Stopping it helps the rest.", &[("usage", &usage)])
            };
            rows = rows.child(
                h_flex()
                    .min_w_0()
                    .items_start()
                    .gap_2()
                    .text_color(extra.warning)
                    .child(div().mt_0p5().flex_none().child(icon(Lucide::TriangleAlert)))
                    .child(div().min_w_0().flex_1().child(note)),
            );
        }
        let instance = thread
            .provider_instance_id
            .clone()
            .or_else(|| {
                thread
                    .model_selection
                    .as_ref()
                    .and_then(|s| s.get("instanceId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        if let Some(provider) = config.provider(&instance) {
            let selection = thread.model_selection.clone().unwrap_or(Value::Null);
            let label = config.model_label(&selection);
            let label = if label.is_empty() {
                selection.get("model").and_then(Value::as_str).unwrap_or("").to_owned()
            } else {
                label
            };
            rows = rows.child(line(
                div().opacity(0.6).child(provider_logo(&provider.driver, 12., cx)).into_any_element(),
                label.into(),
                soft,
            ));
        }
        let previous: Vec<String> = thread
            .provider_instance_history
            .iter()
            .filter(|id| **id != instance)
            .map(|id| config.provider(id).map_or_else(|| id.clone(), |p| p.display_name.clone()))
            .collect();
        if !previous.is_empty() {
            rows = rows.child(line(
                icon(Lucide::ArrowRightLeft),
                t_text("Handed off from {1}", &[&previous.join(", ")], None).into(),

                soft,
            ));
        }
        if thread.last_error.is_some() {
            let usage_limit = thread.last_error_class.as_deref() == Some("usage_limit");
            let color = if usage_limit { extra.warning } else { theme.danger };
            rows = rows.child(
                h_flex()
                    .min_w_0()
                    .h(px(16.))
                    .gap_2()
                    .text_color(color)
                    .child(div().flex_none().child(icon(Lucide::CircleAlert)))
                    .child(div().min_w_0().truncate().child(if usage_limit {
                        t("Usage limit reached")
                    } else {
                        t("Error occurred")
                    })),
            );
        }
        let card = v_flex()
            .max_w(px(322.))
            .p_3()
            .gap_2()
            .rounded(px(6.))
            .border_1()
            .border_color(super::popup::glass_border(cx))
            .map(|d| super::popup::glass_backdrop(d, cx))
            .shadow(vec![
                BoxShadow {
                    color: hsla(0., 0., 0., 0.25),
                    offset: point(px(0.), px(20.)),
                    blur_radius: px(25.),
                    spread_radius: px(-5.),
                    inset: false,
                },
                BoxShadow {
                    color: hsla(0., 0., 0., 0.25),
                    offset: point(px(0.), px(8.)),
                    blur_radius: px(10.),
                    spread_radius: px(-6.),
                    inset: false,
                },
            ])
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .tw(12., 15.)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(thread.display_title().to_owned()),
            )
            .child(rows)
            .children(self.hover_card_pull_requests(thread, &environment, cx));
        div()
            .absolute()
            .top(px(-1.))
            .left(relative(1.))
            .child(
                deferred(
                    anchored()
                        .offset(point(px(5.), px(0.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(card),
                )
                .with_priority(2),
            )
            .into_any_element()
    }

    /// `orchestration.searchThreads`, 120ms after the last keystroke, for words of 3+ letters.
    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query.trim().chars().take(200).collect();
        self.matches.clear();
        self.search_failed = false;
        let wants_server = self
            .query
            .split_whitespace()
            .any(|word| word.chars().filter(|c| c.is_alphanumeric()).count() >= 3);
        if !wants_server {
            self.searching = false;
            self.search_task = None;
            cx.notify();
            return;
        }
        self.searching = true;
        let mut input = json!({"query": self.query});
        let scope = self.scope(cx);
        if !scope.is_empty() {
            input["projectIds"] = json!(scope);
        }
        let stores = self.stores.clone();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            // Every connected environment searches its own threads.
            let reply = cx.update(|cx| stores.search_threads(input, cx));
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.searching = false;
                match result {
                    Ok(Ok(value)) => {
                        this.matches = value
                            .get("matches")
                            .and_then(Value::as_array)
                            .map(|matches| {
                                matches
                                    .iter()
                                    .filter_map(|m| {
                                        Some(SearchMatch {
                                            thread_id: m.get("threadId")?.as_str()?.to_owned(),
                                            snippet: m
                                                .get("snippet")
                                                .and_then(Value::as_str)
                                                .unwrap_or("")
                                                .to_owned(),
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if let Some(threads) = value.get("threads").and_then(Value::as_array) {
                            let rows = threads
                                .iter()
                                .filter_map(|t| serde_json::from_value(t.clone()).ok())
                                .collect();
                            this.stores.shell.update(cx, |store, cx| {
                                store.shell.add_older_settled(rows);
                                cx.notify();
                            });
                        }
                    }
                    _ => this.search_failed = true,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Local title matches first, then threads with message matches.
    fn search_results(&self, cx: &App) -> Vec<String> {
        let scope = self.scope(cx);
        let shell = &self.stores.shell.read(cx).shell;
        let needle = self.query.to_lowercase();
        let mut ids: Vec<String> = shell
            .threads
            .iter()
            .filter(|t| t.is_listed())
            .filter(|t| scope.is_empty() || scope.contains(&t.project_id))
            .filter(|t| t.title.to_lowercase().contains(&needle))
            .map(|t| t.id.clone())
            .collect();
        for m in &self.matches {
            if !ids.contains(&m.thread_id) && shell.thread(&m.thread_id).is_some_and(|t| t.is_listed()) {
                ids.push(m.thread_id.clone());
            }
        }
        ids
    }

    fn toggle_shelf(&mut self, section: Section, cx: &mut Context<Self>) {
        if !self.expanded_shelves.remove(&section) {
            self.expanded_shelves.insert(section);
        }
        cx.notify();
    }

    /// `orchestration.getOlderSettledThreads`, 25 at a time from the oldest row the scope shows.
    fn load_older_settled(&mut self, cx: &mut Context<Self>) {
        let scope = self.scope(cx);
        let shell = &self.stores.shell.read(cx).shell;
        let Some(cut) = shell.older_settled.clone() else {
            return;
        };
        let cursor = shell
            .threads
            .iter()
            .filter(|t| t.settled_override.as_deref() == Some("settled"))
            .filter(|t| scope.is_empty() || scope.contains(&t.project_id))
            .filter_map(|t| Some((t.settled_at.clone()?, t.id.clone())))
            .min()
            .map(|(settled_at, id)| json!({"settledAt": settled_at, "threadId": id}))
            .or_else(|| cut.get("before").cloned());
        let Some(before) = cursor else { return };
        self.loading_older = true;
        let mut input = json!({"before": before, "limit": SETTLED_PAGE});
        if !scope.is_empty() {
            input["projectIds"] = json!(scope);
        }
        // The cut is the main environment's shell's.
        let reply = self
            .stores
            .client
            .on(&self.stores.main_env(cx))
            .call_with_reply("orchestration.getOlderSettledThreads", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.loading_older = false;
                if let Ok(Ok(value)) = result {
                    let rows: Vec<ThreadShell> = value
                        .get("threads")
                        .and_then(Value::as_array)
                        .map(|t| {
                            t.iter()
                                .filter_map(|t| serde_json::from_value(t.clone()).ok())
                                .collect()
                        })
                        .unwrap_or_default();
                    this.stores.shell.update(cx, |store, cx| {
                        store.shell.add_older_settled(rows);
                        cx.notify();
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_rename(&mut self, thread: &ThreadShell, window: &mut Window, cx: &mut Context<Self>) {
        let title = thread.title.clone();
        let id = thread.id.clone();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let subscription_id = id.clone();
        cx.subscribe_in(
            &input,
            window,
            move |this, state, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    // Enter hands the keyboard back to the row, as its input unmounts.
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.tree.focus_after_render(&subscription_id);
                    }
                    let title = state.read(cx).value().trim().to_string();
                    this.finish_rename(&subscription_id, title, cx);
                }
                _ => {}
            },
        )
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        self.renaming = Some((id, input));
        cx.notify();
    }

    /// Sidebar.tsx: an empty title is rejected, an unchanged one sends nothing.
    fn finish_rename(&mut self, thread_id: &str, title: String, cx: &mut Context<Self>) {
        if self.renaming.as_ref().map(|(id, _)| id.as_str()) != Some(thread_id) {
            return;
        }
        self.renaming = None;
        let current = self
            .stores
            .shell
            .read(cx)
            .shell
            .thread(thread_id)
            .map(|t| t.title.clone());
        if title.is_empty() {
            self.stores
                .show_toast(Toast::warning(t("Thread title cannot be empty")), cx);
        } else if current.as_deref() != Some(title.as_str()) {
            self.stores.dispatch(commands::rename(thread_id, &title));
        }
        cx.notify();
    }

    pub(crate) fn render_status(status: RowStatus, size: f32, cx: &App) -> Div {
        let extra = theme::extra(cx);
        let muted = cx.theme().muted_foreground;
        let (icon, color) = match status {
            RowStatus::SettingUp | RowStatus::Working | RowStatus::Goal => {
                (Lucide::CircleDashed, extra.info_foreground)
            }
            RowStatus::Waiting => (Lucide::CircleDotDashed, muted),
            RowStatus::Approval => (Lucide::ShieldQuestionMark, extra.warning_foreground),
            RowStatus::Input => (Lucide::MessageCircleQuestionMark, extra.indigo),
            RowStatus::Request => (Lucide::UserRound, extra.indigo),
            RowStatus::Limited => (Lucide::CircleAlert, extra.warning_foreground),
            RowStatus::Failed => (Lucide::CircleAlert, extra.error_foreground),
            RowStatus::Woke => (Lucide::AlarmClock, extra.warning_foreground),
            RowStatus::Done => (Lucide::CircleCheck, extra.success_foreground),
        };
        h_flex()
            .gap_1()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .child(lucide(icon).size(px(size)).text_color(color))
            .child(status.label())
    }

    /// The projects the list is filtered to; empty shows every project.
    fn scope(&self, cx: &App) -> Vec<String> {
        resolve_scope(
            &self.stores.prefs.read(cx).prefs.sidebar_project_scope,
            &self.stores.shell.read(cx).shell.projects,
        )
    }

    /// A new scope starts the list, and its settled tail, from the top.
    fn set_scope(&mut self, scope: Vec<String>, cx: &mut Context<Self>) {
        // A selection made under one scope can hold threads the next one hides.
        self.selection.clear();
        self.stores.prefs.update(cx, |prefs, cx| {
            prefs.update(|p| p.sidebar_project_scope = scope, cx)
        });
        self.settled_visible = SETTLED_INITIAL;
        self.scroll.set_offset(point(px(0.), px(0.)));
        if !self.query.is_empty() {
            self.set_query(self.query.clone(), cx);
        }
        cx.notify();
    }

    /// `resolveSidebarRouteReveal`: history, links and the palette can open a thread the scope
    /// hides, and the scope widens to all projects to show it.
    fn reveal_route(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.reveal.clone() else {
            return;
        };
        let Some(project) = self
            .stores
            .shell
            .read(cx)
            .shell
            .thread(&id)
            .map(|t| t.project_id.clone())
        else {
            return;
        };
        self.reveal = None;
        let scope = self.scope(cx);
        if !scope.is_empty() && !scope.contains(&project) {
            self.set_scope(Vec::new(), cx);
        }
    }

    fn menu_state(&self, thread: &ThreadShell, cx: &App) -> MenuState {
        let now = chrono::Utc::now().timestamp_millis();
        let config = &self.stores.config.read(cx).config;
        let loaded = !config.raw.is_null();
        let shell = &self.stores.shell.read(cx).shell;
        let project_filter = shell
            .project(&thread.project_id)
            .filter(|p| p.archived_at.is_none())
            .map(|p| (p.title.clone(), self.scope(cx).contains(&p.id)));
        MenuState {
            branch: thread.branch.clone(),
            project_filter,
            pinned: thread.pinned_at.is_some(),
            settled: thread.settled_override.as_deref() == Some("settled"),
            auto_settle_enabled: thread.auto_settle_disabled_at.is_none(),
            snoozed: thread.section(now) == Section::Snoozed,
            can_snooze_now: thread.can_snooze(now),
            regenerating_title: thread.title_regeneration.is_some(),
            running: thread.is_live(),
            can_mark_unread: thread.can_mark_unread(),
            can_rename: self.query.is_empty(),
            supports: Supports {
                settlement: loaded,
                auto_settle_opt_out: config
                    .raw
                    .pointer("/environment/capabilities/threadAutoSettleOptOut")
                    .and_then(Value::as_bool)
                    == Some(true),
                snooze: loaded,
                pinning: loaded,
                title_regeneration: loaded,
            },
            snooze_presets: snooze::presets_for(
                &config.settings,
                chrono::Local::now(),
                crate::i18n::intl::TimestampFormat::of(&self.stores.prefs.read(cx).prefs),
            ),
        }
    }

    /// `handleThreadContextMenu`: the thread's menu where the pointer is, as an OS menu; a
    /// selected row's menu acts on the whole selection.
    fn show_thread_menu(
        &mut self,
        thread_id: &str,
        position: Point<Pixels>,
        in_search: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !in_search && self.selection.contains(thread_id) {
            self.show_bulk_menu(position, thread_id, window, cx);
            return;
        }
        let Some(thread) = self.stores.shell.read(cx).shell.thread(thread_id).cloned() else {
            return;
        };
        let entries = thread_menu::entries(&thread_menu::build_items(&self.menu_state(&thread, cx)));
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        thread_menu::native_menu(entries, thread_id).show(position, window, cx);
    }

    /// The picked item of a thread's menu, after the menu has closed.
    pub fn run_menu(&mut self, action: &ThreadMenu, window: &mut Window, cx: &mut Context<Self>) {
        if let Choice::Bulk(bulk) = &action.choice {
            self.run_bulk(bulk, window, cx);
            return;
        }
        let Some(thread) = self
            .stores
            .shell
            .read(cx)
            .shell
            .thread(&action.thread_id)
            .cloned()
        else {
            return;
        };
        let id = thread.id.as_str();
        let stores = self.stores.clone();
        let copy = |text: String, cx: &mut App| cx.write_to_clipboard(ClipboardItem::new_string(text));
        match &action.choice {
            Choice::NewThreadOnBranch => stores.navigate(
                Route::Draft {
                    project_id: Some(thread.project_id.clone()),
                },
                cx,
            ),
            Choice::Pin => stores.dispatch(commands::pin(id)),
            Choice::Unpin => self.unpin(id, &thread.title, cx),
            Choice::Settle => park_settle(&stores, &thread, cx),
            Choice::Unsettle => stores.dispatch(commands::unsettle(id)),
            Choice::Snooze(preset) => match preset.until_at_pick(chrono::Utc::now()) {
                Some(until) => self.snooze_and_advance(id, &until, &[], cx),
                None => snooze_with(&stores, id, preset, cx),
            },
            Choice::SnoozeCustom => self.request_custom_snooze(thread.id.clone(), cx),
            Choice::Wake => stores.dispatch(commands::unsnooze(id)),
            Choice::Rename => self.start_rename(&thread, window, cx),
            Choice::RegenerateTitle if thread.title_regeneration.is_none() => {
                stores.dispatch(commands::regenerate_title(id))
            }
            Choice::RegenerateTitle => {}
            Choice::MarkUnread => stores.dispatch(commands::mark_unread(id)),
            Choice::FilterByProject => {
                let scope = if self.scope(cx).contains(&thread.project_id) {
                    Vec::new()
                } else {
                    vec![thread.project_id.clone()]
                };
                self.set_scope(scope, cx);
            }
            Choice::AutoSettle(enabled) => stores.dispatch(commands::set_auto_settle(id, *enabled)),
            Choice::CopyPath => {
                let path = thread.worktree_path.clone().or_else(|| {
                    stores
                        .shell
                        .read(cx)
                        .shell
                        .project(&thread.project_id)
                        .map(|p| p.workspace_root.clone())
                        .filter(|root| !root.is_empty())
                });
                match path {
                    Some(path) => copy(path, cx),
                    None => {
                        let toast = Toast::error(t("Path unavailable"))
                            .description(t("This thread does not have a workspace path to copy."));
                        stores.show_toast(toast, cx);
                    }
                }
            }
            Choice::CopyBranch => {
                if let Some(branch) = thread.branch.clone() {
                    copy(branch, cx);
                }
            }
            Choice::CopyThread => {
                let environment = stores
                    .config
                    .read(cx)
                    .config
                    .raw
                    .pointer("/environment/environmentId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                copy(hosted_thread_link(&environment, id), cx);
            }
            Choice::CopyThreadId => copy(thread.id.clone(), cx),
            Choice::ProjectSettings => cx.emit(SidebarEvent::ProjectSettings(thread.project_id.clone())),
            Choice::Archive => self.archive(&thread, window, cx),
            Choice::Delete => self.delete(&thread, window, cx),
            Choice::Bulk(_) => {}
        }
    }

    /// `requestCustomSnooze` then `attemptSnooze` for one thread.
    fn request_custom_snooze(&mut self, thread_id: String, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let pick: super::snooze_dialog::SnoozePick = Rc::new(move |until, cx| {
            let _ = view.update(cx, |this, cx| this.snooze_and_advance(&thread_id, &until, &[], cx));
        });
        cx.emit(SidebarEvent::CustomSnooze(pick));
    }

    /// `confirmAndUnpinThread`.
    fn unpin(&mut self, id: &str, title: &str, cx: &mut Context<Self>) {
        if !self.stores.prefs.read(cx).prefs.confirm_thread_unpin {
            unpin_undoable(&self.stores, id, cx);
            return;
        }
        let stores = self.stores.clone();
        let id = id.to_owned();
        cx.emit(SidebarEvent::Confirm(Confirm {
            title: t_with("Unpin thread \"{title}\"?", &[("title", title)]).into(),
            description: Some(t("This will move the thread out of your pinned section.").into()),
            destructive: false,
            on_confirm: Rc::new(move |_, cx| unpin_undoable(&stores, &id, cx)),
        }));
    }

    /// `attemptSettle`: the row's Settle button and the shortcut move on from the open thread.
    pub fn settle_and_advance(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        self.settle_with(thread_id, &[], cx);
    }

    /// `attemptSettle` with `coSettlingKeys`: the threads settling together are skipped when
    /// moving on.
    fn settle_with(&mut self, thread_id: &str, co: &[String], cx: &mut Context<Self>) {
        let route = self.forward_route(thread_id, co, cx);
        if let Some(thread) = self.stores.shell.read(cx).shell.thread(thread_id).cloned() {
            park_settle(&self.stores, &thread, cx);
        }
        if let Some(route) = route {
            self.stores.navigate(route, cx);
        }
    }

    /// `attemptSnooze`.
    fn snooze_and_advance(&mut self, thread_id: &str, until: &str, co: &[String], cx: &mut Context<Self>) {
        let route = self.forward_route(thread_id, co, cx);
        let steps = undo_plan(UndoAction::Snoozed, self.stores.shell.read(cx).shell.thread(thread_id));
        self.stores.dispatch(commands::snooze(thread_id, until));
        self.stores.undoable(UndoAction::Snoozed, thread_id, steps, cx);
        if let Some(route) = route {
            self.stores.navigate(route, cx);
        }
    }

    /// `SidebarThreadUndoNotice`: fills the utility row's free space. The summary drops out
    /// first, then the shortcut label, leaving the undo icon.
    /// `SidebarUtilityMenu`: Settings, Pull requests, Issues and Usage, or Back on a utility
    /// page (`isSidebarUtilityPage`), which returns to the last main view.
    fn render_utility_items(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let route = self.stores.nav.read(cx).route.clone();
        let tip = super::widgets::tip;
        if route.is_utility_page() {
            let extra = theme::extra(cx);
            let stores = self.stores.clone();
            let theme = cx.theme();
            let foreground = theme.sidebar_foreground;
            let hover = extra.row_hover;
            let pressed = extra.row_active;
            return vec![
                h_flex()
                    .id("sidebar-back")
                    .group("sidebar-back")
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .px(px(10.))
                    .gap_2()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(extra.sidebar_muted)
                    .hover(move |s| s.bg(hover).text_color(foreground))
                    .active(move |s| s.bg(pressed).text_color(foreground))
                    .child(
                        div()
                            .id("sidebar-back-icon")
                            .flex_none()
                            .text_color(extra.sidebar_icon)
                            .group_hover("sidebar-back", move |s| s.text_color(foreground))
                            .child(lucide(Lucide::ArrowLeft).size(px(16.))),
                    )
                    .child(div().min_w_0().truncate().child(t_jsx("Back")))
                    .on_click(move |_, _, cx| {
                        let main = stores.nav.read(cx).main_route();
                        stores.navigate(main, cx);
                    })
                    .into_any_element(),
            ];
        }
        let config = &self.stores.config.read(cx).config;
        let pull_requests = !config.raw.is_null();
        let issues = config.capability("issues");
        let page = |id: &'static str, icon: Lucide, label: &str, page: crate::state::Page, cx: &mut Context<Self>| {
            let stores = self.stores.clone();
            icon_button(id, icon, 32., 16., cx)
                .tooltip(tip(label.to_owned()))
                .on_click(move |_, _, cx| stores.navigate(Route::Page(page), cx))
                .into_any_element()
        };
        let settings = {
            let stores = self.stores.clone();
            icon_button("settings", Lucide::Settings, 32., 16., cx)
                .tooltip(tip(t("Settings")))
                .on_click(move |_, _, cx| stores.navigate(Route::Settings, cx))
                .into_any_element()
        };
        let mut items = vec![settings];
        if pull_requests {
            items.push(page(
                "pull-requests",
                Lucide::GitPullRequestArrow,
                &t("Pull requests"),
                crate::state::Page::PullRequests,
                cx,
            ));
        }
        if issues {
            let issues = t_ctx("Issues", "sidebar link to the list of issues");
            items.push(page("issues", Lucide::CircleDot, &issues, crate::state::Page::Issues, cx));
        }
        items.push(page(
            "usage",
            Lucide::ChartNoAxesColumn,
            &t("Usage"),
            crate::state::Page::Usage,
            cx,
        ));
        items
    }

    fn render_undo_notice(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let spacer = div().flex_1().min_w_0();
        let Some((action, count)) = self.stores.undo.read(cx).notice() else {
            return spacer.into_any_element();
        };
        let summary = action.short_summary(count);
        // `threadUndoLabel`.
        let label = match super::keys::label("thread.undo", cx) {
            Some(shortcut) => t_with("{shortcut} to undo", &[("shortcut", &shortcut)]),
            None => t("Undo"),
        };
        let theme = cx.theme();
        let extra = theme::extra(cx);
        // The row: 8px inset, four 32px buttons with 4px gaps, then this, then the 32px update
        // button inside the sidebar's 1px edge.
        let width = f32::from(self.stores.layout.read(cx).sidebar_width) - 197.;
        let size = px(11.);
        let mut font = window.text_style().font();
        let measure = |text: &str, font: Font| {
            f32::from(super::tracked::width(text, font, size, 0., window))
        };
        let summary_width = measure(&summary, font.clone());
        font.weight = FontWeight::MEDIUM;
        let label_width = measure(&label, font);
        let show_label = label_width <= width;
        let show_summary = show_label && label_width + 4. + summary_width <= width;
        let stores = self.stores.clone();
        let foreground = theme.foreground;
        spacer
            .h(px(24.))
            .flex()
            .items_center()
            .justify_end()
            .gap_1()
            .overflow_hidden()
            .tw(11., 24.)
            .text_color(extra.sidebar_muted)
            .when(show_summary, |d| d.child(super::tracked::tracked(summary, 0.)))
            .when(show_label || width > 16., |d| {
                d.child(
                    div()
                        .id("thread-undo")
                        .flex_none()
                        .cursor_pointer()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(foreground)
                        .hover(|b| b.underline())
                        .map(|b| {
                            if show_label {
                                b.child(super::tracked::tracked(label, 0.))
                            } else {
                                b.h(px(24.)).flex().items_center().child(lucide(Lucide::Undo2).size(px(16.)))
                            }
                        })
                        .on_click(move |_, _, cx| {
                            stores.undo_latest(cx);
                        }),
                )
            })
            .into_any_element()
    }

    /// `archiveThread`: undoable, and the open thread gives way to a new one in its project.
    fn archive(&mut self, thread: &ThreadShell, window: &mut Window, cx: &mut Context<Self>) {
        let archive = {
            let stores = self.stores.clone();
            let id = thread.id.clone();
            let project_id = thread.project_id.clone();
            move |_: &mut Window, cx: &mut App| {
                stores.dispatch(commands::archive(&id));
                stores.undoable(UndoAction::Archived, &id, vec![commands::unarchive(&id)], cx);
                leave_thread(&stores, &id, &project_id, cx);
            }
        };
        if !self.stores.prefs.read(cx).prefs.confirm_thread_archive {
            archive(window, cx);
            return;
        }
        cx.emit(SidebarEvent::Confirm(Confirm {
            title: t_with("Archive thread \"{title}\"?", &[("title", &thread.title)]).into(),
            description: None,
            destructive: false,
            on_confirm: Rc::new(archive),
        }));
    }

    fn delete(&mut self, thread: &ThreadShell, window: &mut Window, cx: &mut Context<Self>) {
        let delete = {
            let stores = self.stores.clone();
            let id = thread.id.clone();
            let project_id = thread.project_id.clone();
            move |_: &mut Window, cx: &mut App| {
                stores.dispatch(commands::delete(&id));
                leave_thread(&stores, &id, &project_id, cx);
            }
        };
        if !self.stores.prefs.read(cx).prefs.confirm_thread_delete {
            delete(window, cx);
            return;
        }
        cx.emit(SidebarEvent::Confirm(Confirm {
            title: t_with("Delete thread \"{title}\"?", &[("title", &thread.title)]).into(),
            description: Some(t("This permanently clears conversation history for this thread.").into()),
            destructive: true,
            on_confirm: Rc::new(delete),
        }));
    }

    /// `SidebarSectionHeader` (`CollapsibleSectionHeader`): the label, the count and a chevron.
    fn render_shelf_header(
        &self,
        section: Section,
        count: usize,
        first: bool,
        tone: list::Tone,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let extra = theme::extra(cx);
        let theme = cx.theme();
        let expanded = self.expanded_shelves.contains(&section);
        let color = match tone {
            list::Tone::Muted => extra.sidebar_muted,
            list::Tone::Emphasized => theme.sidebar_foreground.opacity(0.8),
            list::Tone::Accent => theme.primary,
        };
        let shelf = h_flex()
            .id(SharedString::from(format!("shelf-{}", section.label())))
            .relative()
            .when(first, |h| h.mt_auto())
            .h(px(32.))
            .flex_none()
            .px(px(10.))
            .gap_2()
            .rounded(px(6.))
            .cursor_pointer()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .child(section.title())

            .child(div().flex_1())
            .child(
                div()
                    .font_weight(FontWeight::NORMAL)
                    .child(count.to_string()),
            )
            .child(
                lucide(if expanded {
                    Lucide::ChevronDown
                } else {
                    Lucide::ChevronRight
                })
                .size(px(12.)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_shelf(section, cx)));
        // `focus-visible:ring-ring/70`.
        let ring = Self::ring_color(cx).opacity(0.7);
        self.tree.focusable(shelf, &tree::shelf_id(section), 6., ring)
    }

    fn row_context(&self, cx: &App) -> RowContext {
        let config = &self.stores.config.read(cx).config;
        let shell = &self.stores.shell.read(cx).shell;
        RowContext {
            drivers: self
                .stores
                .environments
                .read(cx)
                .configs
                .values()
                .flat_map(|c| c.read(cx).config.providers.iter().map(|p| (p.instance_id.clone(), p.driver.clone())).collect::<Vec<_>>())
                .chain(config.providers.iter().map(|p| (p.instance_id.clone(), p.driver.clone())))
                .collect(),
            projects: shell
                .projects
                .iter()
                .map(|p| (p.id.clone(), p.title.clone()))
                .collect(),
            environment: config.environment_label(),
            environments: self
                .stores
                .environment_views(cx)
                .into_iter()
                .map(|view| {
                    let icon = view.machine_icon();
                    (view.id, (view.label, icon))
                })
                .collect(),
            layout: crate::model::row_layout::resolve(
                self.stores
                    .prefs
                    .read(cx)
                    .prefs
                    .client
                    .get("sidebarRowLayout")
                    .unwrap_or(&Value::Null),
            ),
            culprits: config
                .host_pressure
                .as_ref()
                .and_then(|p| p.get("heaviestAgents").and_then(Value::as_array))
                .into_iter()
                .flatten()
                .filter_map(|a| a.get("threadId").and_then(Value::as_str))
                .filter(|id| crate::model::host_pressure::is_culprit(config.host_pressure.as_ref(), id))
                .map(str::to_owned)
                .collect(),
        }
    }

    /// The header's Projects button: the sidebar's project filter (`SidebarThreadHeader`
    /// `projectScope`). It shows the scoped projects' badges in place of its folder.
    fn render_scope_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let scope = self.scope(cx);
        let names: Vec<String> = {
            let shell = &self.stores.shell.read(cx).shell;
            scope
                .iter()
                .filter_map(|id| shell.project(id).map(|p| p.title.clone()))
                .collect()
        };
        let icon: AnyElement = match names.as_slice() {
            [] => lucide(Lucide::Folder)
                .size(px(16.))
                .text_color(extra.icon_muted)
                .into_any_element(),
            [name] => project_badge(name, 16., cx).into_any_element(),
            [first, second, ..] => h_flex()
                .child(project_badge(first, 14., cx))
                .child(
                    // `-ml-1 ring-2 ring-sidebar`: the ring is padding pulled back by margins.
                    div()
                        .p(px(2.))
                        .m(px(-2.))
                        .ml(px(-6.))
                        .rounded(px(5.5))
                        .bg(theme.sidebar)
                        .child(project_badge(second, 14., cx)),
                )
                .into_any_element(),
        };
        let tooltip = if names.is_empty() {
            t("Projects")
        } else {
            t_with("Projects: {projects}", &[("projects", &names.join(", "))])
        };
        let trigger = div()
            .id("project-scope")
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|b| b.bg(extra.row_hover))
            .child(icon);
        let view = cx.entity().downgrade();
        let search = self.scope_search.clone();
        let query = self.scope_query.clone();
        let stores = self.stores.clone();
        let clear = view.clone();
        Popover::new("project-scope-menu")
            .appearance(false)
            .anchor(Anchor::TopLeft)
            .track_focus(&search.focus_handle(cx))
            .on_open_change(move |open, window, cx| {
                if !*open {
                    let _ = clear.update(cx, |this, cx| {
                        this.scope_search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        this.scope_query.clear();
                    });
                }
            })
            .trigger(super::popup::trigger(trigger).tooltip(tooltip))
            .content(move |_, _, cx| {
                // Ranked only while the list is open, not on every sidebar render.
                let choices = {
                    let shell = &stores.shell.read(cx).shell;
                    scope_choices(&shell.projects, &shell.threads, &query)
                };
                let searching = !query.trim().is_empty();
                render_scope_menu(&view, &search, &choices, &scope, searching, cx)
            })
            .into_any_element()
    }

    /// The list's empty state: no projects, a scope with nothing active, or no threads.
    fn render_empty(
        &self,
        no_projects: bool,
        scope_names: &[String],
        has_settled: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let action = |id: &'static str, icon: Option<Lucide>, label: String| {
            let hover_text = theme.sidebar_foreground;
            h_flex()
                .id(id)
                .gap_1p5()
                .px(px(10.))
                .py_1()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.sidebar_border)
                .cursor_pointer()
                .tw_2xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(extra.sidebar_muted)
                .hover(move |b| b.bg(extra.row_hover).text_color(hover_text))
                .children(icon.map(|icon| lucide(icon).size(px(12.)).mx(px(-2.))))
                .child(label)
        };
        let block = v_flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_6()
            .text_center()
            .tw_xs()
            .text_color(theme.muted_foreground.opacity(0.6));
        if no_projects {
            return block.child(t_jsx("No projects yet")).child(
                action("empty-add-project", Some(Lucide::Plus), t_jsx("Add project"))
                    .on_click(cx.listener(|_, _, window, cx| super::add_project(window, cx))),
            );
        }
        let Some(first) = scope_names.first() else {
            return block.child(t_jsx("No threads yet"));
        };
        let many = scope_names.len() > 1;
        let message = match (has_settled, many) {
            (true, true) => t("No active threads in these projects"),
            (true, false) => t_with("No active threads in {project}", &[("project", first)]),
            (false, true) => t("No threads in these projects yet"),
            (false, false) => t_with("No threads in {project} yet", &[("project", first)]),
        };
        block.child(message).child(
            action("empty-show-all", None, t_jsx("Show all projects"))

                .on_click(cx.listener(|this, _, _, cx| this.set_scope(Vec::new(), cx))),
        )
    }
}

/// `ProjectScopeRowIcon`: a project's icon, with a check badge while it is in the scope.
fn scope_row_icon(icon: impl IntoElement, selected: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div().relative().flex_none().child(icon).when(selected, |d| {
        d.child(
            div()
                .absolute()
                .right(px(-6.))
                .bottom(px(-6.))
                .size(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(theme.popover)
                .bg(theme.primary)
                .child(
                    lucide(Lucide::Check)
                        .size(px(8.))
                        .text_color(theme.primary_foreground),
                ),
        )
    })
}

/// The Projects combobox: search, Add project, All projects, then each project. A click scopes
/// to one project; Shift-click adds or removes it and keeps the list open.
fn render_scope_menu(
    view: &WeakEntity<SidebarView>,
    search: &Entity<InputState>,
    choices: &[Project],
    scope: &[String],
    searching: bool,
    cx: &mut Context<PopoverState>,
) -> Div {
    let popover = cx.entity();
    let theme = cx.theme().clone();
    let hover = theme.foreground.opacity(0.09);
    let row = |id: SharedString| {
        h_flex()
            .id(id)
            .min_h(px(32.))
            .px_2()
            .py_1()
            .gap_2()
            .rounded(px(4.))
            .cursor_pointer()
            .tw_sm()
            .text_color(theme.foreground)
            .hover(move |s| s.bg(hover))
    };
    let label = |text: String| div().flex_1().min_w_0().truncate().child(text);
    let mut list = v_flex().p_1();
    if !searching {
        let popover_add = popover.clone();
        list = list
            .child(
                row("scope-add-project".into())
                    .child(
                        lucide(Lucide::FolderPlus)
                            .size(px(16.))
                            .flex_none()
                            .text_color(theme.muted_foreground),
                    )
                    .child(label(t("Add project")))
                    .on_click(move |_, window, cx| {
                        popover_add.update(cx, |state, cx| state.dismiss(window, cx));
                        super::add_project(window, cx);
                    }),
            )
            .child({
                let view = view.clone();
                let popover = popover.clone();
                row("scope-all".into())
                    .child(scope_row_icon(
                        lucide(Lucide::Folder)
                            .size(px(16.))
                            .text_color(theme.muted_foreground),
                        scope.is_empty(),
                        cx,
                    ))
                    .child(label(t("All projects")))
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.set_scope(Vec::new(), cx));
                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                    })
            });
    }
    // `pickableProjectGroups`: one row per project, however many machines hold it.
    let stores = Stores::get(cx);
    let mode = crate::environment::grouping::GroupingMode::parse(
        super::settings::client_value(&stores.prefs.read(cx).prefs, "sidebarProjectGroupingMode").as_str(),
    );
    let all = stores.shell.read(cx).shell.projects.clone();
    let mut groups: Vec<(&Project, Vec<&Project>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for project in choices {
        let key = crate::environment::grouping::logical_key(project, mode);
        if !seen.insert(key) {
            continue;
        }
        groups.push((project, crate::environment::grouping::members(project, &all, mode)));
    }
    let spans = {
        let mut envs = std::collections::HashSet::new();
        groups
            .iter()
            .flat_map(|(_, members)| members.iter())
            .any(|m| envs.insert(m.environment_id.clone()) && envs.len() > 1)
    };
    for (project, members) in groups {
        let view = view.clone();
        let popover = popover.clone();
        let ids: Vec<String> = if members.is_empty() {
            vec![project.id.clone()]
        } else {
            members.iter().map(|m| m.id.clone()).collect()
        };
        let selected = ids.iter().any(|id| scope.contains(id));
        let badge = spans
            .then(|| project_environment_badge(&project.id, &members, &stores, cx))
            .flatten();
        list = list.child(
            row(SharedString::from(format!("scope-{}", project.id)))
                .child(scope_row_icon(
                    project_badge(&project.title, 16., cx),
                    selected,
                    cx,
                ))
                .child(label(project.title.clone()))
                .children(badge)
                .on_click(move |event, window, cx| {
                    let shift = event.modifiers().shift;
                    let _ = view.update(cx, |this, cx| {
                        let mut next = this.scope(cx);
                        if shift {
                            if ids.iter().any(|id| next.contains(id)) {
                                next.retain(|p| !ids.contains(p));
                            } else {
                                next.extend(ids.iter().cloned());
                            }
                        } else {
                            next = ids.clone();
                        }
                        this.set_scope(next, cx);
                    });
                    if !shift {
                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                    }
                }),
        );
    }
    if searching && choices.is_empty() {
        list = list.child(
            div()
                .p_2()
                .text_center()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(t_jsx("No matching projects.")),
        );
    }
    super::popup::surface(cx)
        .w(px(288.))
        .overflow_hidden()
        .child(
            div().px_3().pt(px(10.)).child(
                div()
                    .relative()
                    .pb(px(6.))
                    .border_b_1()
                    .border_color(theme.border.opacity(0.7))
                    .child(
                        div().absolute().top(px(5.)).left_0().child(
                            lucide(Lucide::Search)
                                .size(px(16.))
                                .text_color(theme.muted_foreground.opacity(0.55)),
                        ),
                    )
                    .child(
                        Input::new(search)
                            .appearance(false)
                            .h(px(26.))
                            .pl(px(20.))
                            .pr_0()
                            .text_size(px(14.)),
                    ),
            ),
        )
        .child(list)
}

/// `ProjectEnvironmentBadge`: the machine icon of a project group that lives elsewhere, saying
/// "On {labels}" when none of it is on this machine and "Also on {labels}" when some is.
pub(crate) fn project_environment_badge(
    id: &str,
    members: &[&Project],
    stores: &Stores,
    cx: &App,
) -> Option<AnyElement> {
    let main = stores.main_env(cx);
    let views = stores.environment_views(cx);
    let mut remote: Vec<(String, Lucide)> = members
        .iter()
        .filter(|m| m.environment_id != main)
        .map(|m| {
            views
                .iter()
                .find(|v| v.id == m.environment_id)
                .map(|v| (v.label.clone(), v.machine_icon()))
                .unwrap_or_else(|| (t_ctx("Remote", "machine location"), Lucide::Server))
        })
        .collect();
    remote.sort_by(|a, b| a.0.cmp(&b.0));
    let (_, icon) = remote.first().cloned()?;
    let mut labels: Vec<String> = Vec::new();
    for (label, _) in &remote {
        if !labels.contains(label) {
            labels.push(label.clone());
        }
    }
    let labels = labels.join(", ");
    let description = if remote.len() < members.len() {
        t_with("Also on {labels}", &[("labels", &labels)])
    } else {
        t_with("On {labels}", &[("labels", &labels)])
    };
    Some(
        div()
            .id(SharedString::from(format!("project-environments-{id}")))
            .flex_none()
            .flex()
            .items_center()
            .text_color(cx.theme().muted_foreground)
            .tooltip(super::widgets::tip(description))
            .child(lucide(icon).size(px(14.)))
            .into_any_element(),
    )
}

/// `pickSnoozePreset` then `attemptSnooze`.
fn snooze_with(stores: &Stores, thread_id: &str, preset: &snooze::Preset, cx: &mut App) {
    match preset.until_at_pick(chrono::Utc::now()) {
        Some(until) => {
            stores.dispatch(commands::snooze(thread_id, &until));
            stores.undoable(UndoAction::Snoozed, thread_id, vec![commands::unsnooze(thread_id)], cx);
        }
        None => {
            let toast = Toast::warning(t("Could not snooze thread"))
                .description(t("That snooze time has passed. Choose another time."));

            stores.show_toast(toast, cx);
        }
    }
}

/// An archived or deleted thread that is open gives way to a new thread in its project.
/// `settleThread`: undoable from the sidebar footer.
pub fn park_settle(stores: &Stores, thread: &ThreadShell, cx: &mut App) {
    let steps = undo_plan(UndoAction::Settled, Some(thread));
    stores.dispatch(commands::settle(&thread.id));
    stores.undoable(UndoAction::Settled, &thread.id, steps, cx);
}

/// `unpinThread`: undoable, restoring its place among the pinned.
pub fn unpin_undoable(stores: &Stores, thread_id: &str, cx: &mut App) {
    let steps = undo_plan(UndoAction::Unpinned, stores.shell.read(cx).shell.thread(thread_id));
    stores.dispatch(commands::unpin(thread_id));
    stores.undoable(UndoAction::Unpinned, thread_id, steps, cx);
}

/// mod+z undoes the footer's notice outside text fields and terminals, and inside a text field
/// too until another key is pressed after the notice appeared (`threadUndoClaimsShortcut`).
pub fn intercept_undo(cx: &mut App) -> Subscription {
    cx.intercept_keystrokes(|event, _, cx| {
        let key = &event.keystroke;
        if key.is_modifier_key() {
            return;
        }
        let stores = Stores::get(cx);
        let (notice, claimed) = {
            let undo = stores.undo.read(cx);
            (undo.notice().is_some(), undo.claimed)
        };
        let sidebar_open = stores.layout.read(cx).sidebar_open;
        // `registerThreadUndoCommands`: a shown notice claims the chord from text fields; a
        // collapsed sidebar hides it, so they keep their own undo.
        let mut context = super::keys::context_of(&event.context_stack);
        if sidebar_open && claimed {
            context = context.set("editableFocus", false);
        }
        let undo_key = notice
            && super::keys::resolve(key, &context, cx).as_deref() == Some("thread.undo");
        if undo_key
            && !stores.nav.read(cx).route.is_modal()
            && !context.get("CommandPalette")
            && !context.get("modelPickerOpen")
        {
            stores.undo_latest(cx);
            cx.stop_propagation();
            return;
        }
        if claimed {
            stores.undo.update(cx, |undo, _| undo.claimed = false);
        }
    })
}

fn leave_thread(stores: &Stores, thread_id: &str, project_id: &str, cx: &mut App) {
    if stores.nav.read(cx).route == Route::Thread(thread_id.to_owned()) {
        stores.navigate(
            Route::Draft {
                project_id: Some(project_id.to_owned()),
            },
            cx,
        );
    }
}

/// `hostedThreadLink` (`packages/shared/src/threadLinks.ts`): opens the thread from anywhere.
/// Even URL-safe punctuation is escaped, so a sentence's closing period never joins an id.
fn hosted_thread_link(environment_id: &str, thread_id: &str) -> String {
    let segment = |id: &str| {
        id.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => (b as char).to_string(),
                b => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    format!(
        "https://app.t3.codes/threads/{}/{}",
        segment(environment_id),
        segment(thread_id)
    )
}

impl SidebarView {
    /// `SidebarHostPressureWarning`: one pill for a strained machine, its details in a popover.
    fn render_host_pressure(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::model::host_pressure as hp;
        let config = &self.stores.config.read(cx).config;
        let pressure = config.host_pressure.clone()?;
        let environment_id = config
            .raw
            .pointer("/environment/environmentId")
            .and_then(Value::as_str)
            .unwrap_or("local")
            .to_owned();
        let name = config.environment_label();
        let now = chrono::Utc::now().timestamp_millis();
        let dismissals = self.stores.prefs.read(cx).prefs.host_pressure_dismissals.clone();
        let kinds = hp::shown_kinds(&dismissals, &environment_id, &pressure, now);
        let first = *kinds.first()?;
        let theme = cx.theme();
        let extra = theme::extra(cx);
        let dark = theme.is_dark();
        let warning = extra.warning;
        let foreground = extra.warning_foreground;
        let sidebar = theme.sidebar;
        let until_clear = hp::can_hide_until_clear(&pressure);
        let hide = {
            let stores = self.stores.clone();
            let environment_id = environment_id.clone();
            let pressure = pressure.clone();
            let kinds: Vec<String> = kinds.iter().map(|k| (*k).to_owned()).collect();
            move |choice: hp::Hide, cx: &mut App| {
                let now = chrono::Utc::now().timestamp_millis();
                let tomorrow = (chrono::Local::now() + chrono::Duration::days(1))
                    .date_naive()
                    .and_hms_opt(9, 0, 0)
                    .and_then(|t| t.and_local_timezone(chrono::Local).single())
                    .map_or(now + 86_400_000, |t| t.timestamp_millis());
                let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
                stores.prefs.update(cx, |store, cx| {
                    store.prefs.host_pressure_dismissals = hp::hide(
                        &store.prefs.host_pressure_dismissals,
                        &environment_id,
                        &pressure,
                        &kinds,
                        choice,
                        now,
                        tomorrow,
                    );
                    store.prefs.save();
                    cx.notify();
                });
            }
        };
        let hide = std::rc::Rc::new(hide);
        let pill = h_flex()
            .id("host-pressure")
            .w_full()
            .h(px(24.))
            .px(px(7.))
            .gap_1p5()
            .rounded(px(8.))
            .border_1()
            .border_color(warning.opacity(0.32))
            // Opaque over the sidebar: GPUI draws `shadow_xs` under the whole box, so a translucent
            // fill would let it darken the pill.
            .bg(sidebar.blend(warning.opacity(if dark { 0.16 } else { 0.08 })))
            .shadow_xs()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(foreground)
            .cursor_pointer()
            .hover(move |p| {
                p.border_color(warning.opacity(0.4))
                    .bg(sidebar.blend(warning.opacity(if dark { 0.24 } else { 0.16 })))
            })
            .child(div().mx(px(-2.)).child(lucide(Lucide::TriangleAlert).size(px(14.))))
            .child(div().mr_5().min_w_0().truncate().child(hp::title(first, &name)));
        let dismiss = {
            let hide = hide.clone();
            div()
                .id("host-pressure-dismiss")
                .absolute()
                .top_0()
                .bottom_0()
                .right_1()
                .flex()
                .items_center()
                .invisible()
                .group_hover("host-pressure-pill", |d| d.visible())
                .child(
                    h_flex()
                        .id("host-pressure-dismiss-button")
                        .size_4()
                        .justify_center()
                        .rounded(px(4.))
                        .text_color(foreground.opacity(0.64))
                        .hover(move |b| b.bg(warning.opacity(0.24)).text_color(foreground))
                        .tooltip(tip(t("Dismiss notice")))
                        .child(lucide(Lucide::X).size(px(12.)))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            hide(if until_clear { hp::Hide::UntilClear } else { hp::Hide::Hour }, cx)
                        }),
                )
        };
        let stores = self.stores.clone();
        let details = move |popover: Entity<gpui_kit::component::popover::PopoverState>,
                            cx: &App| {
            let theme = cx.theme();
            let muted = theme.muted_foreground;
            let fg = theme.foreground;
            let by_cpu = hp::ranked_by_cpu(&pressure);
            let agents = pressure
                .get("heaviestAgents")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let link = |id: SharedString, label: SharedString, tone: Hsla| {
                div()
                    .id(id)
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tone)
                    .cursor_pointer()
                    .hover(move |d| d.text_color(fg).underline())
                    // Rounded to the nearest pixel, so the footer's four labels fit on one line
                    // as they do in Chromium instead of each rounding up.
                    .child(super::tracked::tracked(label, 0.))
            };
            let mut card = super::popup::surface(cx).p_3().max_w(px(360.));
            for (index, kind) in kinds.iter().enumerate() {
                card = card.child(
                    v_flex()
                        .when(index > 0, |v| v.mt_3())
                        .when(hp::starts_title_group(&kinds, index), |v| {
                            v.child(
                                div()
                                    .tw(14., 14.)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(hp::title(kind, &name)),
                            )
                        })
                        .child(
                            div()
                                .mt_1()
                                .max_w(px(256.))
                                .tw_2xs()
                                .text_color(muted)
                                .child(hp::explanation(kind, &pressure)),
                        ),
                );
            }
            if !agents.is_empty() {
                let mut list = v_flex().mt_2().gap_1();
                for (index, agent) in agents.iter().enumerate() {
                    let thread_id = agent.get("threadId").and_then(Value::as_str).map(str::to_owned);
                    let thread_title = thread_id
                        .as_deref()
                        .and_then(|id| stores.shell.read(cx).shell.thread(id))
                        .map(|t| t.display_title().to_owned());
                    let label = thread_title.unwrap_or_else(|| {
                        let agent_name = agent.get("agent").and_then(Value::as_str).unwrap_or("agent");
                        if thread_id.is_none() {
                            t_with("{agent} (shared)", &[("agent", agent_name)])
                        } else {
                            agent_name.to_owned()
                        }
                    });
                    let mut row = h_flex().min_w_0().gap_2().tw_xs();
                    row = match thread_id.clone() {
                        Some(id) => {
                            let stores = stores.clone();
                            let popover = popover.clone();
                            row.child(div().flex_1().min_w_0().truncate().child(
                                link(SharedString::from(format!("pressure-agent-{index}")), label.into(), fg)
                                    .on_click(move |_, window, cx| {
                                        stores.navigate(Route::Thread(id.clone()), cx);
                                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    }),
                            ))
                        }
                        None => row.child(div().flex_1().min_w_0().truncate().child(label)),
                    };
                    row = row.child(div().flex_none().text_color(muted).child(hp::agent_usage(agent, by_cpu)));
                    if let Some(id) = thread_id {
                        let stores = stores.clone();
                        row = row.child(
                            link(SharedString::from(format!("pressure-stop-{index}")), t_jsx("Force stop").into(), muted)
                                .on_click(move |_, _, _| {
                                    stores.client.call(
                                        "orchestration.forceStopThread",
                                        serde_json::json!({"threadId": id}),
                                    )
                                }),
                        );
                    }
                    list = list.child(row);
                }
                card = card.child(list);
            }
            let mut footer = h_flex()
                .mt_3()
                .pt_2()
                .gap_x_3()
                .flex_wrap()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .tw_xs()
                .child(div().text_color(muted).child(super::tracked::tracked(t_jsx("Dismiss notice"), 0.)));
            let options: Vec<(&str, String, hp::Hide)> = [
                until_clear.then(|| ("clear", t_jsx("Until it clears"), hp::Hide::UntilClear)),
                Some(("hour", t_jsx("For 1 hour"), hp::Hide::Hour)),
                Some(("tomorrow", t_jsx("Until tomorrow"), hp::Hide::Tomorrow)),
            ]
            .into_iter()
            .flatten()
            .collect();
            for (key, label, choice) in options {
                let hide = hide.clone();
                let popover = popover.clone();
                footer = footer.child(
                    link(SharedString::from(format!("pressure-hide-{key}")), label.into(), fg)

                        .on_click(move |_, window, cx| {
                            hide(choice, cx);
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                        }),
                );
            }
            card.child(footer)
        };
        Some(
            div()
                .mx_2()
                // `SidebarFooter`'s `pt-1` above the pill and `gap-2` below it. The web's wrapper
                // is a line box one pixel taller than the inline-flex pill.
                .mt_1()
                .mb_1()
                .pb(px(1.))
                .relative()
                .group("host-pressure-pill")
                .child(
                    gpui_kit::component::popover::Popover::new("host-pressure-popover")
                        .appearance(false)
                        .anchor(Anchor::BottomLeft)
                        .trigger_style(StyleRefinement::default().w_full())
                        .trigger(super::popup::trigger(pill))
                        .content(move |_, _, cx| details(cx.entity(), cx)),
                )
                .child(dismiss)
                .into_any_element(),
        )
    }
}

/// Wide enough for any sidebar width; the art is left-anchored, so the sidebar clips its right.
const BACKDROP_WIDTH: f32 = 1024.;

impl SidebarView {
    fn backdrop(&mut self, cx: &App) -> Option<Arc<Image>> {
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
        if let Some((cached, image)) = &self.backdrop
            && *cached == key
        {
            return Some(image.clone());
        }
        let image = super::stage::image(key.0, &art, BACKDROP_WIDTH, theme::extra(cx).stage_fade);
        self.backdrop = Some((key, image.clone()));
        Some(image)
    }
}

/// A sidebar header button: ghost, or `media-navigation` (white) over the stage art.
fn header_button(
    id: &'static str,
    icon: Lucide,
    icon_size: f32,
    on_art: bool,
    cx: &App,
) -> Stateful<Div> {
    if !on_art {
        return icon_button(id, icon, 28., icon_size, cx);
    }
    div()
        .id(id)
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .text_color(white().opacity(0.9))
        .hover(|b| b.bg(white().opacity(0.1)).text_color(white()))
        .child(lucide(icon).size(px(icon_size)))
}

impl Render for SidebarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug::render("sidebar");
        super::widgets::sync_placeholder(&self.search, t_ctx("Search", "search field placeholder"), window, cx);
        super::widgets::sync_placeholder(&self.scope_search, t("Search projects..."), window, cx);
        let backdrop = self.backdrop(cx);

        let on_art = backdrop.is_some();
        crate::stats::bump(&crate::stats::SIDEBAR_RENDERS);
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let nav = self.stores.nav.read(cx);
        let (can_back, can_forward) = (nav.can_go_back(), nav.can_go_forward());
        let stores = self.stores.clone();
        let history = |id: &'static str, icon: Lucide, enabled: bool, back: bool, cx: &App| {
            let stores = stores.clone();
            header_button(id, icon, 14., on_art, cx)
                .when(!enabled, |b| b.opacity(0.64).cursor_default())
                .tooltip(tip(if back {
                    super::keys::titled(&t("Go back"), "navigation.back", cx)
                } else {
                    super::keys::titled(&t("Go forward"), "navigation.forward", cx)
                }))
                .on_click(move |_, _, cx| {
                    if back {
                        stores.go_back(cx)
                    } else {
                        stores.go_forward(cx)
                    }
                })
        };
        // `resolveScopedNewThreadProjectRef`: one scoped project takes new threads; Shift opts out.
        let new_thread = {
            let stores = self.stores.clone();
            // The folder sidebar's header button never takes the scope's project.
            let scoped = Some(self.scope(cx))
                .filter(|s| s.len() == 1 && !self.folder_mode(cx))
                .map(|s| s[0].clone());
            move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
                let project_id = scoped.clone().filter(|_| !event.modifiers().shift);
                stores.navigate(Route::Draft { project_id }, cx);
            }
        };
        let toggle_sidebar = |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            window.dispatch_action(Box::new(super::ToggleSidebar), cx);
        };
        let home = {
            let stores = self.stores.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                stores.navigate(Route::Draft { project_id: None }, cx)
            }
        };
        // `SidebarChromeHeader`: toggle at 13px (after the traffic lights on macOS), the
        // wordmark at 52px, then back and forward; the whole row drags the window.
        let header = super::chrome::drag_area(
            h_flex()
                .id("sidebar-chrome")
                .h(px(super::chrome::top_bar()))
                .flex_none()
                .pl(px(super::chrome::BRAND_LEFT))
                .child(
                    // The sidebar is open whenever this renders: `PanelLeftClose`.
                    header_button("toggle-sidebar", Lucide::PanelLeftClose, 16., on_art, cx)
                        .tooltip(tip(
                            match super::keys::label_in(
                                "sidebar.toggle",
                                super::keys::context().set(
                                    "usagePageOpen",
                                    self.stores.nav.read(cx).route
                                        == Route::Page(crate::state::Page::Usage),
                                ),
                                cx,
                            ) {
                                Some(shortcut) => {
                                    t_with("Toggle main sidebar ({shortcut})", &[("shortcut", &shortcut)])
                                }
                                None => t("Toggle main sidebar"),
                            },
                        ))
                        .on_click(toggle_sidebar),
                )
                .child(
                    h_flex()
                        .id("brand")
                        .ml(px(11.))
                        .h(px(28.))
                        .gap_1()
                        .items_center()
                        .cursor_pointer()
                        .on_click(home)
                        .child(
                            svg()
                                .path("app-icons/T3Wordmark.svg")
                                .w(px(17.))
                                .h(px(10.))
                                .text_color(if on_art {
                                    white()
                                } else {
                                    theme.sidebar_foreground
                                }),
                        )
                        .child(
                            div()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if on_art {
                                    white().opacity(0.7)
                                } else {
                                    extra.sidebar_muted
                                })
                                .child(tracked("Code", TIGHT)),
                        ),
                )
                .child(div().w(px(4.)))
                .child(history("back", Lucide::ArrowLeft, can_back, true, cx))
                .child(history("forward", Lucide::ArrowRight, can_forward, false, cx)),
        );
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(theme.sidebar)
            // A drag follows the pointer anywhere in the window, and ends wherever it is let go.
            .on_drag_move::<ThreadDrag>(cx.listener(|this, event: &DragMoveEvent<ThreadDrag>, _, cx| {
                this.drag_moved(event.event.position, cx)
            }))
            .on_drag_move::<drag::SweepDrag>(cx.listener(
                |this, event: &DragMoveEvent<drag::SweepDrag>, _, cx| {
                    this.sweep_moved(event.event.position, cx)
                },
            ))
            .capture_any_mouse_up(cx.listener(|this, _, window, cx| this.mouse_released(window, cx)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.mouse_released(window, cx)),
            )
            .child(super::grain::layer(size(
                px(BACKDROP_WIDTH),
                window.viewport_size().height,
            )))
            .children(backdrop.map(|image| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(80.))
                    .overflow_hidden()
                    .child(img(image).w(px(BACKDROP_WIDTH)).h(px(80.)))
            }))
            .child(header)
            .child(
                h_flex()
                    .px_2()
                    .pt_2()
                    .pb_2()
                    .gap_0()
                    .child(
                        h_flex()
                            .h(px(32.))
                            .flex_1()
                            .min_w_0()
                            .pl_2()
                            .gap_2()
                            .rounded(px(6.))
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(extra.sidebar_muted)
                            .hover(|h| h.bg(extra.row_hover))
                            .child(
                                lucide(Lucide::Search)
                                    .size(px(16.))
                                    .text_color(extra.sidebar_icon),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.search)
                                        .appearance(false)
                                        .cleanable(true)
                                        .px_0()
                                        .h(px(30.)),
                                ),
                            ),
                    )
                    .child(self.render_scope_picker(cx))
                    .child(
                        icon_button("new-thread", Lucide::SquarePen, 28., 16., cx)
                            .tooltip(tip(
                                match super::keys::label("chat.new", cx)
                                    .or_else(|| super::keys::label("chat.newLocal", cx))
                                {
                                    Some(shortcut) => {
                                        t_with("New thread ({shortcut})", &[("shortcut", &shortcut)])
                                    }
                                    None => t("New thread"),
                                },
                            ))
                            .on_click(new_thread),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_children_prepainted({
                        let frame = self.frame.clone();
                        move |bounds, _, _| {
                            if let Some(viewport) = bounds.first() {
                                frame.borrow_mut().viewport = *viewport;
                            }
                        }
                    })
                    .child(
                        div()
                            .id("sidebar-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            // `TooltipScrollDismissArea`: a scrolled row's card would point elsewhere.
                            .on_scroll(cx.listener(|this, _, _, cx| this.close_hover_card(cx)))
                            .px_2()
                            .pb_2()
                            .child(self.render_list(window, cx)),
                    )
                    .child(super::widgets::scrollbar("sidebar-scrollbar", &self.scroll, cx)),
            )
            .children(self.render_host_pressure(cx))
            .child(
                h_flex()
                    .px_2()
                    .pt_1()
                    .pb_2()
                    .gap_1()
                    .flex_none()
                    .children(self.render_utility_items(cx))
                    .when(
                        !self.stores.nav.read(cx).route.is_utility_page()
                            || self.stores.undo.read(cx).notice().is_some(),
                        |row| row.child(self.render_undo_notice(window, cx)),
                    )
                    // `SidebarUpdatePill`: with no update feed it is a disabled round icon.
                    .child(
                        div()
                            .id("updates")
                            .size(px(32.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .opacity(0.6)
                            .cursor_not_allowed()
                            // The detail is the desktop updater's own message, which it never translates.
                            .tooltip(tip({
                                let state = crate::update::global(cx).map(|u| u.read(cx).state().clone());
                                match crate::update::logic::idle_tooltip(state.as_ref()) {
                                    (title, Some(detail)) => t_with("{tooltip}: {detail}", &[("tooltip", &title), ("detail", &detail)]),
                                    (title, None) => title,
                                }
                            }))
                            .child(
                                lucide(Lucide::RefreshCw)
                                    .size(px(16.))
                                    .text_color(extra.sidebar_icon),
                            ),
                    ),
            )
    }
}

/// The row's snooze button (`ThreadSnoozeMenu`): a 24x20 clock opening the preset menu.
fn snooze_trigger(thread_id: &str, stores: Stores, cx: &mut Context<SidebarView>) -> AnyElement {
    let view = cx.entity().downgrade();
    let extra = theme::extra(cx);
    let theme = cx.theme();
    let hover = theme.foreground;
    let trigger = h_flex()
        .id(SharedString::from(format!("snooze-{thread_id}")))
        .w(px(24.))
        .h(px(20.))
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_color(extra.sidebar_secondary_label)
        .hover(move |b| b.text_color(hover))
        .child(lucide(Lucide::Clock).size(px(12.)));
    let id = thread_id.to_owned();
    Popover::new(SharedString::from(format!("snooze-menu-{thread_id}")))
        .appearance(false)
        .anchor(Anchor::TopLeft)
        .trigger(super::popup::trigger(trigger).tooltip(t_jsx("Snooze thread")))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let mut menu = super::popup::menu(cx);
            let current = crate::state::Stores::get(cx);
            let format = crate::i18n::intl::TimestampFormat::of(&current.prefs.read(cx).prefs);
            let presets = snooze::presets_for(&current.config.read(cx).config.settings, chrono::Local::now(), format);
            let has_presets = !presets.is_empty();
            for (index, preset) in presets.into_iter().enumerate() {
                let stores = stores.clone();
                let id = id.clone();
                let popover = popover.clone();
                let row_view = view.clone();
                menu = menu.child(
                    super::popup::item(SharedString::from(format!("snooze-{index}")), cx)
                        .child(preset.label.clone())
                        .when(!preset.detail.is_empty(), |item| {
                            item.child(
                                div()
                                    .ml_auto()
                                    .pl_4()
                                    .flex_none()
                                    .text_color(theme::extra(cx).secondary_label)
                                    .child(preset.detail.clone()),
                            )
                        })
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            match preset.until_at_pick(chrono::Utc::now()) {
                                Some(until) => {
                                    let _ = row_view.update(cx, |sidebar, cx| {
                                        sidebar.snooze_and_advance(&id, &until, &[], cx)
                                    });
                                }
                                None => snooze_with(&stores, &id, &preset, cx),
                            }
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                        }),
                );
            }
            let view = view.clone();
            let id = id.clone();
            menu.when(has_presets, |menu| menu.child(super::popup::separator(cx)))
                .child(
                    super::popup::item("snooze-custom", cx)
                        .child(t_jsx("Custom…"))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = view.update(cx, |sidebar, cx| {
                                sidebar.request_custom_snooze(id.clone(), cx)

                            });
                        }),
                )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{hosted_thread_link, resolve_scope, scope_choices};
    use crate::model::ThreadShell;
    use crate::model::shell::Project;
    use serde_json::json;

    fn project(id: &str, title: &str, archived: bool) -> Project {
        serde_json::from_value(json!({
            "id": id,
            "title": title,
            "archivedAt": archived.then_some("2026-01-01T00:00:00Z"),
            "updatedAt": "2026-01-01T00:00:00Z",
        }))
        .unwrap()
    }

    fn thread(project: &str, at: &str) -> ThreadShell {
        serde_json::from_value(json!({
            "id": format!("t-{project}"), "projectId": project, "title": "t", "status": "idle",
            "latestUserMessageAt": at,
        }))
        .unwrap()
    }

    #[test]
    fn scope_drops_gone_and_archived_projects() {
        let projects = [project("a", "A", false), project("b", "B", true)];
        let scope = ["a".to_owned(), "b".to_owned(), "gone".to_owned()];
        assert_eq!(resolve_scope(&scope, &projects), ["a"]);
        assert!(resolve_scope(&scope[1..], &projects).is_empty());
    }

    #[test]
    fn scope_choices_follow_activity_and_search() {
        let projects = [
            project("a", "Alpha", false),
            project("b", "Beta", false),
            project("c", "Archived", true),
        ];
        let threads = [
            thread("a", "2026-02-01T00:00:00Z"),
            thread("b", "2026-03-01T00:00:00Z"),
        ];
        let ids = |query: &str| -> Vec<String> {
            scope_choices(&projects, &threads, query)
                .into_iter()
                .map(|p| p.id)
                .collect()
        };
        assert_eq!(ids(""), ["b", "a"]);
        assert_eq!(ids("alp"), ["a"]);
        assert!(ids("archived").is_empty());
    }

    #[test]
    fn hosted_links_escape_every_punctuation_mark() {
        assert_eq!(
            hosted_thread_link("env.1", "thread(2)"),
            "https://app.t3.codes/threads/env%2E1/thread%282%29"
        );
    }
}
