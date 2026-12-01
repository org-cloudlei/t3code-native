//! The thread view: `apps/web/src/components/ChatView.tsx`, `chat/ChatHeader.tsx` and
//! `chat/MessagesTimeline.tsx` with its row components.

pub(crate) mod automation;
mod embeds;
mod history;
mod workflow;

use super::composer::ComposerView;
use super::details::{self, DetailsView};
use super::markdown::{FindColors, FindMarks, FindProbe};
use super::terminal::TerminalView;
use super::thread_find::{self, FindBar, FindBarEvent};
use super::timeline::{self as tl, Cards};
use super::tracked::{TIGHT, tracked};
use super::widgets::{icon_button, lucide, project_badge, tip};
use crate::commands;
use crate::i18n::{t, t_ctx, t_with};
use crate::model::thread::ThreadDetail;
use crate::model::timeline::{Entry, Row, WorkIcon, format_elapsed, now_ms};
use crate::state::{Route, Stores, ThreadStore};
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use super::widgets::Typography;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

pub use super::chrome::top_bar;
/// `--chat-content-max-width` at its default, Comfortable (46rem).
pub const LANE: f32 = 736.;
/// `100%`: the lane fills the canvas between its gutters.
const FULL_LANE: f32 = 1e6;

thread_local! {
    /// `lane_max` as of the last timeline render, for the rows' lanes.
    static LANE_NOW: std::cell::Cell<f32> = const { std::cell::Cell::new(LANE) };
}

/// `--chat-content-max-width` for the Chat width setting: Comfortable, Wide (72rem), or Full.
pub fn lane_max(cx: &App) -> f32 {
    let prefs = &Stores::get(cx).prefs.read(cx).prefs;
    match super::settings::client_value(prefs, "chatWidth").as_str() {
        Some("wide") => 72. * 16.,
        Some("full") => FULL_LANE,
        _ => LANE,
    }
}

/// `--html-preview-max-width` for the HTML preview width setting: the chat lane's, Wide
/// (72rem), or Full.
pub fn html_preview_max(cx: &App) -> f32 {
    let prefs = &Stores::get(cx).prefs.read(cx).prefs;
    match super::settings::client_value(prefs, "htmlPreviewWidth").as_str() {
        Some("wide") => 72. * 16.,
        Some("full") => FULL_LANE,
        _ => lane_max(cx),
    }
}
pub const LANE_GUTTER: f32 = 48.;

/// `ToolActivityIconView muted`: `opacity-70`, and `brightness-60` in light mode, flattened onto
/// the page.
fn muted_tool_icon(color: Hsla, page: Hsla, dark: bool) -> Hsla {
    let color = if dark {
        color
    } else {
        let rgba = color.to_rgb();
        Rgba {
            r: rgba.r * 0.6,
            g: rgba.g * 0.6,
            b: rgba.b * 0.6,
            a: rgba.a,
        }
        .into()
    };
    page.blend(color.opacity(0.7))
}

/// `.chat-composer-lane`: 0.75rem on narrow windows, 3rem from the `sm` breakpoint.
pub fn lane_gutter(window: &Window) -> Pixels {
    if super::chrome::media_width(window) >= px(640.) {
        px(LANE_GUTTER)
    } else {
        px(12.)
    }
}

/// `normalizeProjectPathForComparison`, enough for paths the server reports.
pub(super) fn same_path(a: &str, b: &str) -> bool {
    let trim = |p: &str| p.trim_end_matches(['/', '\\']).to_owned();
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        trim(a).eq_ignore_ascii_case(&trim(b))
    } else {
        trim(a) == trim(b)
    }
}

pub fn work_icon(icon: WorkIcon) -> Lucide {
    match icon {
        WorkIcon::Read => Lucide::Eye,
        WorkIcon::Edit => Lucide::SquarePen,
        WorkIcon::Command => Lucide::Terminal,
        WorkIcon::Web => Lucide::Globe,
        WorkIcon::CodeSearch => Lucide::Search,
        WorkIcon::Tool => Lucide::Wrench,
        WorkIcon::Mixed => Lucide::Hammer,
        WorkIcon::Brain => Lucide::Brain,
        WorkIcon::Bot => Lucide::Bot,
        WorkIcon::Zap => Lucide::Zap,
        WorkIcon::Todo => Lucide::ListTodo,
        WorkIcon::Message => Lucide::MessageCircle,
        WorkIcon::Alert => Lucide::CircleAlert,
    }
}

pub struct ChatView {
    stores: Stores,
    /// The thread shown: the routed one's store, or a side chat's own.
    thread: Entity<ThreadStore>,
    /// A side chat in its parent's right panel (`ChatView embedded`): the timeline and composer
    /// only, without the header, details card, terminal drawer or minimap.
    embedded: bool,
    /// The timeline lane's width as of this render, for rows that depend on what fits.
    lane_width: std::cell::Cell<Pixels>,
    /// `--html-preview-lane-width` and `-offset`: an HTML preview's width and its start past the
    /// chat lane's, while the preview runs wider than the lane.
    html_lane: std::cell::Cell<Option<(f32, f32)>>,
    /// Panel animations for the terminal drawer, with its last height so a closing one keeps it.
    drawer_motion: super::motion::Presence,
    drawer_height: Pixels,
    minimap_active: Option<usize>,
    list: ListState,
    rows: Vec<Row>,
    /// What each row stands for, apart from where its items sit (`history::row_ids`).
    row_ids: Vec<u64>,
    /// Loads that page the bounded window.
    paging: history::Paging,
    /// The parent a workflow coordinator's thread reads its plan from.
    opening_parent: Option<workflow::OpeningParent>,
    expanded_entries: HashSet<usize>,
    /// The automation messages shown in full (`AutomationMessageRow`'s `expanded`).
    expanded_automations: HashSet<String>,
    /// Whether the timeline holds the scheduled tasks stream for its automations' titles.
    automations_stream: bool,
    composer: Entity<ComposerView>,
    details: Option<Entity<DetailsView>>,
    terminal: Option<Entity<TerminalView>>,
    ticker: Option<Task<()>>,
    /// Files from another app are dragged over the conversation.
    file_drag: bool,
    /// "Edit from here" targets by turn item, as of the last row sync.
    revert_counts: std::collections::HashMap<String, i64>,
    revert_key: Option<RevertKey>,
    /// A rewind is in flight (`isRevertingCheckpoint`).
    reverting: bool,
    /// Find in thread over the timeline; a side chat has none.
    find_bar: Option<Entity<FindBar>>,
    find: Find,
    /// The Cite button over a selected response, and a quote being brought into view.
    cite: super::citation::Timeline,
    /// The timeline cards' own state: plans folded, request forms, the queue's controls.
    cards: Entity<Cards>,
    /// The `subscribeWorktreeSetup` stream for the routed thread.
    worktree_stream: Option<(String, Task<()>)>,
    /// Approvals the thread's subagents and side chats wait on, shown above the composer, and
    /// the height they take there.
    child_approvals: tl::approval::ChildApprovals,
    _subscriptions: Vec<Subscription>,
}

/// What the timeline knows of find (`useThreadFindNavigation`).
#[derive(Default)]
struct Find {
    view: Option<thread_find::View>,
    /// The flows the last frame painted for find, which positions read back.
    probe: Rc<FindProbe>,
    /// The selected match and how far revealing it got.
    reveal: Option<(RevealKey, Reveal)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reveal {
    /// Its row was scrolled to the top.
    Jumped,
    /// Its row sits 96px below the top.
    Placed,
    Done,
}

/// `matchKey`: a navigation, its query and the selected match.
type RevealKey = (u64, SharedString, String, usize);

/// `FIND_MATCH_VIEW_MARGIN`.
const FIND_MARGIN: f32 = 96.;

/// The id find names a message (or plan) by: `messageId`, or the plan's item id.
fn entry_id(turn: &crate::model::thread::TurnItem) -> &str {
    match turn.kind.as_str() {
        "user_message" | "assistant_message" => turn.str("messageId").unwrap_or(&turn.id),
        _ => &turn.id,
    }
}

impl ChatView {
    pub fn new(
        composer: Entity<ComposerView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let thread = Stores::get(cx).thread.clone();
        Self::build(composer, thread, false, window, cx)
    }

    /// A side chat's timeline and composer, inside its parent's right panel.
    pub fn embedded(
        composer: Entity<ComposerView>,
        thread: Entity<ThreadStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(composer, thread, true, window, cx)
    }

    fn build(
        composer: Entity<ComposerView>,
        thread: Entity<ThreadStore>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = Stores::get(cx);
        let details = (!embedded).then(|| cx.new(|cx| DetailsView::new(window, cx)));
        let terminal = (!embedded).then(|| cx.new(|cx| TerminalView::new(window, cx)));
        let find_store = (!embedded).then(|| thread_find::store(cx));
        let find_bar = find_store
            .clone()
            .map(|store| cx.new(|cx| FindBar::new(store, window, cx)));
        let cards = cx.new(|_| Cards::default());
        let mut subscriptions = vec![
            cx.observe(&thread, |this, _, cx| this.sync_rows(cx)),
            cx.observe(&stores.shell, |this, _, cx| {
                // The divider and the timeline's end follow the shell, which can land after
                // the detail.
                if this.has_divider(cx) != this.shows_divider()
                    || this.footer_row(cx) != this.rows.last().filter(|r| matches!(r, Row::Footer { .. })).cloned()
                {
                    this.sync_rows(cx);
                }
                let thread_id = this.thread.read(cx).thread_id.clone();
                this.child_approvals.sync(&this.stores, thread_id.as_deref(), cx);
                cx.notify()
            }),
            cx.observe(&cards, |this, _, cx| this.sync_rows(cx)),
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            cx.observe(&stores.nav, |_, _, cx| cx.notify()),
            cx.observe(&stores.layout, |_, _, cx| cx.notify()),
            // The draft hero sits on the stash badge (`data-composer-shoulder-tab`).
            cx.observe_global::<super::composer::stash::Stash>(|_, cx| cx.notify()),
            cx.on_release(|this, cx| this.release_opening_parent(cx)),
        ];
        if let (Some(store), Some(bar)) = (&find_store, &find_bar) {
            subscriptions.push(cx.observe(store, |this, _, cx| this.sync_find(cx)));
            subscriptions.push(cx.subscribe_in(
                bar,
                window,
                |this, _, _: &FindBarEvent, window, cx| {
                    let input = this.composer.read(cx).input();
                    input.update(cx, |state, cx| state.focus(window, cx));
                },
            ));
            let reader = cx.entity().downgrade();
            let composer = composer.clone();
            store.update(cx, |store, _| {
                store.attach(thread_find::Timeline {
                    read_position: Rc::new(move |thread_id, query, cx| {
                        let view = reader.upgrade()?;
                        let this = view.read(cx);
                        (this.thread.read(cx).thread_id.as_deref() == Some(thread_id))
                            .then(|| this.read_find_position(query, cx))
                            .flatten()
                    }),
                    skills: Rc::new(move |cx| composer.read(cx).skill_labels(cx)),
                })
            });
        }
        let weak = cx.entity().downgrade();
        let edits = cx.entity().downgrade();
        composer.update(cx, |composer, _| {
            composer.on_resize = Some(std::rc::Rc::new(move |cx: &mut App| {
                let _ = weak.update(cx, |_, cx| cx.notify());
            }));
            composer.on_queued_edit = Some(std::rc::Rc::new(move |cx: &mut App| {
                let _ = edits.update(cx, |this, cx| this.sync_rows(cx));
            }));
        });
        if let Some(terminal) = &terminal {
            let weak = cx.entity().downgrade();
            terminal.update(cx, |terminal, _| {
                terminal.on_resize = Some(std::rc::Rc::new(move |cx: &mut App| {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }));
            });
        }
        let mut this = Self {
            thread,
            embedded,
            lane_width: std::cell::Cell::new(px(LANE)),
            html_lane: std::cell::Cell::new(None),
            drawer_motion: super::motion::Presence::default(),
            drawer_height: px(0.),
            minimap_active: None,
            stores,
            // Top-aligned like the web timeline, following the tail while it grows.
            list: {
                let list = ListState::new(0, ListAlignment::Top, px(1200.));
                list.set_follow_mode(FollowMode::Tail);
                list
            },
            rows: Vec::new(),
            row_ids: Vec::new(),
            paging: Default::default(),
            opening_parent: None,
            expanded_entries: HashSet::new(),
            expanded_automations: HashSet::new(),
            automations_stream: false,
            composer,
            details,
            terminal,
            ticker: None,
            file_drag: false,
            revert_counts: Default::default(),
            revert_key: None,
            reverting: false,
            find_bar,
            find: Find::default(),
            cite: Default::default(),
            worktree_stream: None,
            child_approvals: {
                let view = cx.entity().downgrade();
                tl::approval::ChildApprovals::new(
                    cards.clone(),
                    Rc::new(move |cx: &mut App| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    }),
                )
            },
            cards,
            _subscriptions: subscriptions,
        };
        let weak = cx.entity().downgrade();
        this.list.set_scroll_handler(move |_, window, cx| {
            let _ = weak.update(cx, |this, cx| this.cite_scrolled(window, cx));
        });
        this.sync_rows(cx);
        this
    }

    /// A side chat or subagent leads with the thread it belongs to (`parentThreadLink`).
    fn has_divider(&self, cx: &App) -> bool {
        self.parent_link(cx).is_some()
    }

    /// `parentThreadLink`: what the thread is to its parent, the parent's title, and the
    /// thread the divider opens. A side chat shown in its parent's panel opens nothing.
    fn parent_link(&self, cx: &App) -> Option<ParentLink> {
        let thread = self.thread.read(cx);
        let id = thread.thread_id.as_deref()?;
        let shell = &self.stores.shell.read(cx).shell;
        let lineage = thread.detail.thread.get("lineage");
        let shell_thread = shell.thread(id);
        let parent = shell_thread
            .and_then(|t| t.lineage.parent_thread_id.clone())
            .or_else(|| {
                lineage
                    .and_then(|l| l.get("parentThreadId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        let side_chat = shell_thread.map_or_else(
            || lineage.and_then(|l| l.get("sideChat")) == Some(&Value::Bool(true)),
            |t| t.side_chat_parent().is_some(),
        );
        let subagent = shell_thread
            .and_then(|t| t.lineage.relationship_to_parent.as_deref())
            .or_else(|| {
                lineage
                    .and_then(|l| l.get("relationshipToParent"))
                    .and_then(Value::as_str)
            })
            == Some("subagent");
        let title = |parent: &str| {
            shell
                .thread(parent)
                .map(|t| t.title.clone())
                .unwrap_or_else(|| t("Parent thread"))
        };
        const DIVIDER: &str = "divider label; the parent thread title follows as a link";
        if let Some(parent) = parent.as_deref().filter(|_| side_chat || subagent) {
            return Some(ParentLink {
                label: if side_chat { t_ctx("Context from", DIVIDER) } else { t_ctx("Subagent of", DIVIDER) },
                detail: title(parent),
                icon: if side_chat { Lucide::MessagesSquare } else { Lucide::Bot },
                open: (!self.embedded).then(|| ParentOpen::Thread(parent.to_owned())),
                action: t("Open parent thread"),
            });
        }
        let field = |key: &str| {
            shell_thread
                .and_then(|t| match key {
                    "workflowRun" => t.workflow_run.clone(),
                    "delegatedFrom" => t.delegated_from.clone(),
                    _ => t.link_origin.clone(),
                })
                .or_else(|| thread.detail.thread.get(key).filter(|v| !v.is_null()).cloned())
        };
        if let Some(run) = field("workflowRun") {
            let part = |key: &str| run.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
            // An agent step leads back to the run, which is where its work is read.
            let environment_id = run.get("environmentId").and_then(Value::as_str).map(str::to_owned);
            return Some(ParentLink {
                label: t("Step of the workflow run"),
                detail: format!("{} · {}", part("workflow"), part("step")),
                icon: Lucide::Bot,
                open: Some(ParentOpen::Run { environment_id, run_id: part("runId") }),
                action: t("Open run"),
            });
        }
        let delegated = field("delegatedFrom")?;
        let parent = delegated.get("threadId").and_then(Value::as_str);
        let title = parent
            .and_then(|p| shell.thread(p))
            .map(|t| t.title.clone())
            .or_else(|| delegated.get("title").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
        // The delegating environment is another machine; this client names it as the link does.
        let environment = field("linkOrigin")
            .and_then(|o| o.get("label").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
        Some(ParentLink {
            label: t_ctx("Subagent of", DIVIDER),
            detail: t_with("{title} on {environment}", &[("title", &title), ("environment", &environment)]),
            icon: Lucide::Bot,
            open: None,
            action: t("Open parent thread"),
        })
    }

    /// The parent thread's divider leads the rows (after the history control).
    fn shows_divider(&self) -> bool {
        self.rows.iter().take(2).any(|r| matches!(r, Row::ContextDivider))
    }

    /// Re-measures only rows that changed, so streaming a reply does not lay out the thread.
    fn sync_rows(&mut self, cx: &mut Context<Self>) {
        self.sync_opening_parent(cx);
        let mut rows = Vec::new();
        // `listHeader`: the history control, then the divider that stands in for the top fade.
        rows.extend(self.history_row(cx));
        if self.has_divider(cx) {
            rows.push(Row::ContextDivider);
        }
        rows.extend(self.thread.read(cx).rows.iter().cloned());
        self.mark_work_errors(&mut rows);
        self.sync_worktree(cx);
        if let Some((row, after)) = self.worktree_row(&rows, cx) {
            rows.insert(after, row);
            // A running setup is the thread's work; nothing thinks yet.
            let running = self.cards.read(cx).worktree.as_ref().is_some_and(|(_, s)| {
                s.get("phase").and_then(Value::as_str) == Some("running")
                    && !tl::worktree::agent_started(s)
            });
            if running {
                rows.retain(|r| !matches!(r, Row::Thinking { .. }));
            }
        }
        rows.extend(self.footer_row(cx));
        let ids = history::row_ids(&rows, &self.thread.read(cx).detail);
        if !self.rows.is_empty() && self.prepend_rows(&rows, &ids) {
            // Older rows arrived above the ones in view; `prepend_rows` spliced them in.
        } else if rows.len() != self.rows.len() || self.rows.is_empty() {
            let reset = self.rows.is_empty()
                || rows.len() < self.rows.len()
                || self.rows.iter().zip(&rows).any(|(a, b)| a != b);
            if reset && self.find.view.is_some() && !self.rows.is_empty() {
                // Find opening a fold keeps the reading position: only the rows between the
                // unchanged ends are laid out again.
                let head = self.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
                let tail = self.rows[head..]
                    .iter()
                    .rev()
                    .zip(rows[head..].iter().rev())
                    .take_while(|(a, b)| a == b)
                    .count();
                self.list
                    .splice(head..self.rows.len() - tail, rows.len() - head - tail);
            } else if reset {
                self.list.reset(rows.len());
                self.list.set_follow_mode(FollowMode::Tail);
            } else {
                let old = self.rows.len();
                self.list.splice(old..old, rows.len() - old);
            }
        } else {
            let mut start = None;
            for (index, (a, b)) in self.rows.iter().zip(&rows).enumerate() {
                if a != b && start.is_none() {
                    start = Some(index);
                }
            }
            // Streaming text changes the item, not the row; the tail is what grows, above the
            // timeline's end when it shows.
            let tail = if matches!(rows.last(), Some(Row::Footer { .. })) { 2 } else { 1 };
            let start = start.unwrap_or(rows.len().saturating_sub(tail));
            if !rows.is_empty() {
                self.list.splice(start..rows.len(), rows.len() - start);
            }
        }
        self.rows = rows;
        self.row_ids = ids;
        self.sync_automations_stream(cx);
        self.load_deferred_work(cx);
        // Streamed text changes none of what rewinding reads, so a token skips this.
        let detail = &self.thread.read(cx).detail;
        let entities = &detail.entities;
        let key = (
            detail.items.len(),
            detail.runs.iter().map(|r| (r.ordinal, r.status.clone())).max(),
            detail.runs.len(),
            entities.checkpoints.len(),
            entities.provider_threads.len(),
            entities.provider_turns.len(),
            entities.attempts.len(),
            detail.thread.get("activeProviderThreadId").cloned(),
        );
        if self.revert_key.as_ref() != Some(&key) {
            self.revert_counts = crate::model::rewind::turn_counts(detail);
            self.revert_key = Some(key);
        }
        let detail = &self.thread.read(cx).detail;
        // Live elapsed times: the run, a Stop or background work, and running subagents.
        let working = detail.active_run().is_some()
            || tl::footer::ticks(&self.timeline_ctx(cx), detail, cx)
            || self.rows.iter().any(|row| {
                matches!(row, Row::Event { item, .. } if detail.items.get(*item).is_some_and(|i| i.kind == "subagent" && i.in_progress()))
            });
        if working && self.ticker.is_none() {
            // The "Working for" timer counts whole seconds; repaint once a second only.
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                        break;
                    }
                }
            }));
        } else if !working {
            self.ticker = None;
        }
        cx.notify();
    }

    /// Follows the find open on this thread: what to paint, the fold its match is in, and live
    /// follow, which an open find releases (`liveFollowEnabled={!findOpen}`).
    fn sync_find(&mut self, cx: &mut Context<Self>) {
        let next = self
            .thread
            .read(cx)
            .thread_id
            .clone()
            .and_then(|id| thread_find::store(cx).read(cx).view(&id));
        if next == self.find.view {
            return;
        }
        let was_open = self.find.view.is_some();
        if next.is_some() && !was_open {
            self.list.set_follow_mode(FollowMode::Normal);
        } else if next.is_none() && was_open {
            // Back to following the tail once the reader returns to it, from where it is.
            let top = self.list.logical_scroll_top();
            self.list.set_follow_mode(FollowMode::Tail);
            self.list.scroll_to(top);
            self.find = Find::default();
        }
        let active = next.as_ref().and_then(|view| view.active.clone());
        self.find.view = next;
        if let Some(active) = active {
            self.open_fold_for(&active, cx);
        }
        cx.notify();
    }

    /// A match inside a folded turn opens its fold, which the reader can fold again.
    fn open_fold_for(&mut self, active: &crate::model::thread_find::FindMatch, cx: &mut Context<Self>) {
        let detail = self.thread.read(cx).detail.clone();
        if self.find_row(&active.entry_id, &detail).is_some() {
            return;
        }
        let run = active.run_id.clone().or_else(|| {
            detail
                .items
                .iter()
                .find(|turn| entry_id(turn) == active.entry_id)
                .and_then(|turn| turn.run_id.clone())
        });
        let Some(run) = run else { return };
        let folded = self
            .rows
            .iter()
            .any(|row| matches!(row, Row::TurnFold { run_id, expanded: false, .. } if *run_id == run));
        if folded {
            self.thread.update(cx, |store, cx| store.toggle_fold(&run, cx));
        }
    }

    /// The row showing the message (or plan) find names `entry`.
    fn find_row(&self, entry: &str, detail: &ThreadDetail) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            Row::User { item, .. } | Row::Assistant { item, .. } | Row::Plan { item } => {
                detail.items.get(*item).is_some_and(|turn| entry_id(turn) == entry)
            }
            _ => false,
        })
    }

    /// The entry a row shows, for the rows find searches.
    fn row_entry(&self, index: usize, detail: &ThreadDetail) -> Option<String> {
        match self.rows.get(index)? {
            Row::User { item, .. } | Row::Assistant { item, .. } | Row::Plan { item } => {
                detail.items.get(*item).map(|turn| entry_id(turn).to_owned())
            }
            _ => None,
        }
    }

    /// `resolveEntry`: the message a row stands for, or the next one after it. A fold stands for
    /// its turn's opening reply when the turn opens with one.
    fn resolve_find_entry(&self, index: usize, detail: &ThreadDetail) -> Option<String> {
        for (offset, row) in self.rows[index..].iter().enumerate() {
            if let Row::TurnFold { run_id, .. } = row {
                let first = detail.items.iter().find(|turn| {
                    turn.run_id.as_deref() == Some(run_id.as_str())
                        && turn.kind != "user_message"
                        && detail.visible(turn)
                });
                if let Some(turn) =
                    first.filter(|t| matches!(t.kind.as_str(), "assistant_message" | "proposed_plan"))
                {
                    return Some(entry_id(turn).to_owned());
                }
                continue;
            }
            if let Some(entry) = self.row_entry(index + offset, detail) {
                return Some(entry);
            }
        }
        None
    }

    /// `composerOverlayHeight`: the timeline's end that the floating composer covers.
    fn timeline_inset(&self, cx: &App) -> Pixels {
        self.composer.read(cx).height.get() + self.child_approvals.height.get() + px(16.)
    }

    /// `readThreadFindPosition`: the first row in view that names a message, and the first of
    /// the query's matches in it that is not above the viewport.
    fn read_find_position(&self, query: &str, cx: &App) -> Option<crate::model::thread_find::Start> {
        let viewport = self.list.viewport_bounds();
        if viewport.size.height <= px(0.) {
            return None;
        }
        let bottom = viewport.bottom() - self.timeline_inset(cx);
        let folded = crate::model::thread_find::fold(query);
        let detail = self.thread.read(cx).detail.clone();
        for index in self.list.logical_scroll_top().item_ix..self.rows.len() {
            let bounds = self.row_bounds(index)?;
            if bounds.bottom() <= viewport.top() {
                continue;
            }
            if bounds.top() >= bottom {
                break;
            }
            let Some(entry) = self.resolve_find_entry(index, &detail) else {
                continue;
            };
            let occurrence = if self.row_entry(index, &detail).as_deref() == Some(entry.as_str()) {
                self.find.probe.first_below(&entry, &folded, viewport.top())
            } else {
                0
            };
            return Some(crate::model::thread_find::Start {
                entry_id: entry,
                occurrence,
            });
        }
        None
    }

    /// Thread find's marks for one message while find is open.
    fn find_marks(&self, turn: &crate::model::thread::TurnItem, cx: &App) -> Option<FindMarks> {
        let view = self.find.view.as_ref()?;
        let entry = entry_id(turn);
        let [background, foreground, active_background, active_foreground] =
            theme::extra(cx).search_match;
        Some(FindMarks {
            query: view.query.clone(),
            active: view
                .active
                .as_ref()
                .filter(|active| active.entry_id == entry)
                .map(|active| active.occurrence),
            colors: FindColors {
                background,
                foreground,
                active_background,
                active_foreground,
            },
            probe: self.find.probe.clone(),
            entry: entry.to_owned().into(),
        })
    }

    /// The list's top padding, which `ListState::bounds_for_item` leaves out of a row's top.
    fn list_top_padding(&self) -> Pixels {
        if self.shows_divider() {
            px(0.)
        } else {
            px(TOP_FADE)
        }
    }

    /// A laid-out row's window bounds.
    fn row_bounds(&self, row: usize) -> Option<Bounds<Pixels>> {
        let mut bounds = self.list.bounds_for_item(row)?;
        bounds.origin.y += self.list_top_padding();
        Some(bounds)
    }

    /// `revealThreadFindMatch`: a match outside the band 96px in from either edge brings its
    /// row to 96px below the top (`scrollToIndex({ viewOffset: 96 })`), then scrolls just far
    /// enough to show the match within the band. A match already in the band stays put.
    fn reveal_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.find.view else { return };
        let Some(active) = &view.active else {
            self.find.reveal = None;
            return;
        };
        let key: RevealKey = (
            view.navigation_id,
            view.query.clone(),
            active.entry_id.clone(),
            active.occurrence,
        );
        let stage = self
            .find
            .reveal
            .as_ref()
            .filter(|(revealing, _)| *revealing == key)
            .map(|(_, stage)| *stage);
        if stage == Some(Reveal::Done) {
            return;
        }
        let detail = self.thread.read(cx).detail.clone();
        // A fold opening for the match, or history the window has not loaded yet.
        let Some(row) = self.find_row(&active.entry_id, &detail) else {
            let entry = active.entry_id.clone();
            self.find_in_history(&key, &entry, cx);
            return;
        };
        let viewport = self.list.viewport_bounds();
        if viewport.size.height <= px(0.) {
            window.request_animation_frame();
            return;
        }
        // Against the text the last frame painted, whichever query it marked.
        let delta = self
            .find
            .probe
            .bounds(&active.entry_id, &view.query, active.occurrence)
            .map(|(top, bottom)| {
                let inset = self.timeline_inset(cx);
                let margin = px(FIND_MARGIN)
                    .min(((viewport.size.height - inset - (bottom - top)) / 2.).max(px(0.)));
                let (band_top, band_bottom) =
                    (viewport.top() + margin, viewport.bottom() - margin - inset);
                if top < band_top {
                    top - band_top
                } else if bottom > band_bottom {
                    bottom - band_bottom
                } else {
                    px(0.)
                }
            })
            .filter(|delta| delta.abs() >= px(1.));
        let next = match stage {
            None if delta.is_none() && self.find.probe.painted(&active.entry_id) => Reveal::Done,
            None => {
                // `scroll_by` cannot seek through rows nobody measured, so the row comes to the
                // top first; the list measures the rows above it as it lays it out.
                self.list.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(0.),
                });
                Reveal::Jumped
            }
            Some(Reveal::Jumped) => {
                if let Some(bounds) = self.row_bounds(row) {
                    let offset = bounds.top() - (viewport.top() + px(FIND_MARGIN));
                    if offset.abs() >= px(1.) {
                        self.list.scroll_by(offset);
                    }
                }
                Reveal::Placed
            }
            Some(_) => {
                if let Some(delta) = delta {
                    self.list.scroll_by(delta);
                }
                Reveal::Done
            }
        };
        if next != Reveal::Done || delta.is_some() {
            window.request_animation_frame();
        }
        self.find.reveal = Some((key, next));
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let detail = self.thread.read(cx).detail.clone();
        let ticking: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| match row {
                Row::WorkingFor { .. } | Row::Footer { .. } | Row::WorktreeSetup { .. } => true,
                Row::Event { item, members } => std::iter::once(item)
                    .chain(members)
                    .any(|i| detail.items.get(*i).is_some_and(|i| i.kind == "subagent" && i.in_progress())),
                _ => false,
            })
            .map(|(index, _)| index)
            .collect();
        for index in &ticking {
            self.list.splice(*index..*index + 1, 1);
        }
        if !ticking.is_empty() {
            cx.notify();
        }
    }

    /// What the timeline's cards share.
    fn timeline_ctx(&self, cx: &App) -> tl::Ctx {
        let thread_id = self.thread.read(cx).thread_id.clone().unwrap_or_default();
        let shell = &self.stores.shell.read(cx).shell;
        let workspace_root = shell.thread(&thread_id).and_then(|t| {
            t.worktree_path
                .clone()
                .or_else(|| shell.project(&t.project_id).map(|p| p.workspace_root.clone()))
        });
        tl::Ctx {
            stores: self.stores.clone(),
            cards: self.cards.clone(),
            thread_id,
            workspace_root,
        }
    }

    /// What the queue borrows from the composer.
    fn queue_edit(&self, cx: &App) -> tl::footer::QueueEdit {
        let composer = self.composer.read(cx);
        let (begin, cancel, send) = (self.composer.clone(), self.composer.clone(), self.composer.clone());
        let stores = self.stores.clone();
        let thread_id = self.thread.read(cx).thread_id.clone().unwrap_or_default();
        tl::footer::QueueEdit {
            editing_run: composer.editing_queued_run(),
            blocked: composer.queued_edit_blocked(cx),
            begin: Rc::new(move |run, text, window, cx| {
                begin.update(cx, |composer, cx| composer.begin_queued_edit(run, text, window, cx))
            }),
            cancel: Rc::new(move |window, cx| {
                cancel.update(cx, |composer, cx| composer.cancel_queued_edit(window, cx))
            }),
            send_command: Rc::new(move |text, cx| {
                let (_, selection) = send.read(cx).send_settings(cx);
                stores.dispatch(commands::send_message(
                    &thread_id,
                    text,
                    &[],
                    commands::DispatchMode::Auto,
                    selection.as_ref(),
                    false,
                ));
            }),
        }
    }

    /// Follows the routed thread's worktree setup while it has a worktree or prepares one.
    fn sync_worktree(&mut self, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread.read(cx).thread_id.clone() else {
            self.worktree_stream = None;
            return;
        };
        if self.worktree_stream.as_ref().is_some_and(|(id, _)| *id == thread_id) {
            return;
        }
        let preparing = self
            .thread
            .read(cx)
            .detail
            .active_run()
            .is_some_and(|r| r.status == "preparing");
        let worktree = self
            .stores
            .shell
            .read(cx)
            .shell
            .thread(&thread_id)
            .is_some_and(|t| t.worktree_path.is_some());
        if !preparing && !worktree {
            return;
        }
        let items = self
            .stores
            .client
            .stream("subscribeWorktreeSetup", json!({"threadId": thread_id}));
        let cards = self.cards.downgrade();
        let id = thread_id.clone();
        let task = cx.spawn(async move |_, cx| {
            while let Ok(crate::client::StreamItem::Item(snapshot)) = items.recv().await {
                let stored = cx.update(|cx| {
                    cards.update(cx, |cards, cx| {
                        // A dropped snapshot is held until the projection has what followed it.
                        if snapshot.is_null() {
                            return;
                        }
                        let sequence = |v: &Value| v.get("sequence").and_then(Value::as_u64).unwrap_or(0);
                        let newer = cards
                            .worktree
                            .as_ref()
                            .is_none_or(|(held, current)| *held != id || sequence(&snapshot) >= sequence(current));
                        if newer {
                            cards.worktree = Some((id.clone(), snapshot));
                            cx.notify();
                        }
                    })
                });
                if stored.is_err() {
                    break;
                }
            }
        });
        self.worktree_stream = Some((thread_id, task));
    }

    /// Where the setup card goes: after the working row while setup holds it, else after the
    /// opening message.
    fn worktree_row(&self, rows: &[Row], cx: &App) -> Option<(Row, usize)> {
        let thread_id = self.thread.read(cx).thread_id.as_deref()?;
        let (owner, snapshot) = self.cards.read(cx).worktree.as_ref()?;
        if owner != thread_id {
            return None;
        }
        let detail = &self.thread.read(cx).detail;
        let started = detail.runs.iter().any(|r| r.raw.get("startedAt").is_some_and(|v| !v.is_null()));
        let follow_up = detail.items.iter().filter(|i| i.kind == "user_message").count() > 1;
        if !tl::worktree::visible(snapshot, started, follow_up) {
            return None;
        }
        let handed_off = tl::worktree::agent_started(snapshot) && started;
        let phase = snapshot.get("phase").and_then(Value::as_str);
        if handed_off && phase == Some("running") {
            return None;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        snapshot.to_string().hash(&mut hasher);
        self.cards.read(cx).worktree_details.hash(&mut hasher);
        let row = Row::WorktreeSetup { key: hasher.finish() };
        let owns_working = !handed_off && matches!(phase, Some("running" | "done"));
        let working = rows.iter().position(|r| matches!(r, Row::WorkingFor { .. }));
        let first_user = rows.iter().position(|r| matches!(r, Row::User { .. }));
        let after = match (owns_working, working, first_user) {
            (true, Some(at), _) => at + 1,
            (_, _, Some(at)) => at + 1,
            _ => rows.len(),
        };
        Some((row, after))
    }

    /// The timeline's end row, when it shows something.
    fn footer_row(&self, cx: &App) -> Option<Row> {
        self.thread.read(cx).thread_id.as_ref()?;
        let detail = &self.thread.read(cx).detail;
        tl::footer::key(&self.timeline_ctx(cx), detail, &self.queue_edit(cx), cx)
            .map(|key| Row::Footer { key })
    }

    /// `useScheduledTaskTitle`: the tasks stream while a shown automation names its task.
    fn sync_automations_stream(&mut self, cx: &mut Context<Self>) {
        let detail = &self.thread.read(cx).detail;
        let wanted = self.rows.iter().any(|row| match row {
            Row::User { item, .. } => detail
                .items
                .get(*item)
                .and_then(|turn| automation::presentation(&turn.raw))
                .is_some_and(|a| a.task_id.is_some()),
            _ => false,
        });
        if wanted != self.automations_stream {
            if wanted {
                self.stores.client.subscribe(automation::STREAM, crate::ui::settings::scheduled::STREAM_TAG, json!({}));
            } else {
                self.stores.client.unsubscribe(automation::STREAM);
            }
            self.automations_stream = wanted;
        }
    }

    fn toggle_automation(&mut self, item_id: &str, cx: &mut Context<Self>) {
        if !self.expanded_automations.remove(item_id) {
            self.expanded_automations.insert(item_id.to_owned());
        }
        let detail = &self.thread.read(cx).detail;
        if let Some(index) = self.rows.iter().position(|row| {
            matches!(row, Row::User { item, .. } if detail.items.get(*item).is_some_and(|t| t.id == item_id))
        }) {
            self.list.splice(index..index + 1, 1);
        }
        cx.notify();
    }

    fn toggle_entry(&mut self, item: usize, cx: &mut Context<Self>) {
        if !self.expanded_entries.remove(&item) {
            self.expanded_entries.insert(item);
        }
        if let Some(index) = self.rows.iter().position(|row| match row {
            Row::Work(entry) => entry.item == item,
            Row::WorkGroup { entries, .. } => entries.iter().any(|e| e.item == item),
            _ => false,
        }) {
            self.list.splice(index..index + 1, 1);
        }
        cx.notify();
    }

    fn lane(child: impl IntoElement, bottom: f32) -> AnyElement {
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(LANE_GUTTER))
            .pb(px(bottom))
            .child(div().w_full().max_w(px(LANE_NOW.get())).child(child))
            .into_any_element()
    }

    fn markdown(id: impl Into<SharedString>, text: &str, _: &App) -> super::markdown::Markdown {
        super::markdown::markdown(id, text)
    }

    fn render_entry(
        &self,
        entry: &Entry,
        detail: &ThreadDetail,
        nested: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let expanded = self.expanded_entries.contains(&entry.item);
        let item_index = entry.item;
        let turn = detail.items.get(entry.item);
        let kind = turn.map(|i| i.kind.as_str()).unwrap_or("");
        let label = entry.label.text();
        // A failed provider turn draws its own row (`failureItem`).
        if let Some(turn) = turn.filter(|t| t.kind == "error" && t.status == "failed") {
            return tl::work::provider_error(turn, &label, cx);
        }
        let ctx = self.timeline_ctx(cx);
        let trailing = turn.and_then(|turn| match turn.kind.as_str() {
            "thread_created" => tl::work::open_created(&ctx, turn, cx),
            "notification" => tl::work::open_notified(&ctx, turn, cx),
            "system_notice" => tl::mcp::SignIn::from_item(turn).map(|s| tl::mcp::action(&ctx, &s, cx)),
            _ => None,
        });
        // `failedToolIconClassName`: `text-tool-error-icon/40` on the page.
        let failed_tint = theme.background.blend(
            if theme.is_dark() { Hsla::from(rgb(0xfca5a5)) } else { theme.danger }.opacity(0.4),
        );
        // `TimelineWorkEntryRow`: warnings in `text-warning`, failures in `text-destructive`.
        let notice_color = match kind {
            "system_notice" | "error" if entry.icon == WorkIcon::Alert => Some(if kind == "error" {
                theme.danger
            } else {
                extra.warning
            }),
            _ => None,
        };
        // A notice's details repeat its row, so it expands only to show text the row cuts off.
        let notice = kind == "system_notice";
        let cut_off = notice && {
            let mut font = window.text_style().font();
            font.weight = FontWeight::MEDIUM;
            let label = super::tracked::width(&label, font, px(14.), 0., window);
            // The row's 2px insets, the 24px icon slot and its 6px gap.
            let room = self.lane_width.get() - px(if nested { 28. } else { 0. }) - px(34.);
            label > room
        };
        // `V2ItemInspector`: a file change opens its diff from its details.
        let file_change = turn.filter(|t| t.kind == "file_change").cloned();
        let expandable = if notice { cut_off } else { entry.detail.is_some() || file_change.is_some() };
        let label_color = notice_color.unwrap_or(if kind == "reasoning" || kind == "todo_list" {
            theme.foreground.opacity(0.8)
        } else {
            extra.secondary_label
        });
        let line = h_flex()
            .id(SharedString::from(format!("entry-{}", entry.item)))
            .min_h(px(24.))
            .gap(px(6.))
            .px_0p5()
            .py_0p5()
            .rounded(px(6.))
            .tw_sm()
            .line_height(relative(1.625))
            .when(expandable, |l| {
                l.cursor_pointer()
                    .hover(|l| l.bg(theme.accent.opacity(0.5)))
            })
            .child(
                div()
                    .size(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        lucide(work_icon(entry.icon))
                            .size(px(16.))
                            .text_color(notice_color.map_or(
                                if entry.failed { failed_tint } else { extra.icon_muted },
                                |color| muted_tool_icon(color, theme.background, theme.is_dark()),
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(notice_color.is_some(), |d| d.font_weight(FontWeight::MEDIUM))
                    .text_color(label_color)
                    .child(label.clone()),
            )
            .children(trailing)
            .when(entry.failed, |l| {
                l.child(lucide(Lucide::X).size(px(12.)).text_color(failed_tint))
            })
            .when(expandable, |l| {
                l.child(
                    lucide(if expanded {
                        Lucide::ChevronDown
                    } else {
                        Lucide::ChevronRight
                    })
                    .size(px(12.))
                    .text_color(extra.icon_muted.opacity(0.7)),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_entry(item_index, cx)));
        let body_text = if notice {
            Some(entry.detail.as_ref().map_or(label, |d| d.text()))
        } else {
            entry.detail.as_ref().map(|d| d.text())
        };
        let body = body_text.filter(|_| expanded && expandable).map(|detail| {
            div()
                .id(SharedString::from(format!("entry-detail-{}", entry.item)))
                .ml(px(28.))
                .mt_1()
                .mb_1()
                .max_h(px(256.))
                .overflow_y_scroll()
                .p_2()
                .rounded(px(6.))
                .bg(theme.muted)
                .text_size(px(11.))
                .font_family(theme.mono_font_family.clone())
                .text_color(extra.secondary_label)
                .whitespace_normal()
                .child(detail)
        });
        let _ = nested;
        let open_diff = file_change.filter(|_| expanded).map(|item| {
            let stores = self.stores.clone();
            let thread_id = self.thread.read(cx).thread_id.clone().unwrap_or_default();
            h_flex().ml(px(28.)).mb_1().child(
                crate::ui::pull_request::parts::xs_button(
                    SharedString::from(format!("entry-open-diff-{}", entry.item)),
                    None,
                    crate::i18n::t_jsx("Open diff"),
                    crate::ui::dialog::Variant::Outline,
                    true,
                    cx,
                )
                .on_click(move |_, _, cx| crate::ui::diff::open_tool_call(&stores, &item, &thread_id, cx)),
            )
        });
        v_flex().child(line).children(body).children(open_diff).into_any_element()
    }

    fn render_row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).cloned() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let detail_rc = self.thread.read(cx).detail.clone();
        let detail = detail_rc.as_ref();
        let thread_id = self.thread.read(cx).thread_id.clone().unwrap_or_default();
        match row {
            Row::ContextDivider => self.render_context_divider(cx),
            Row::History { loading, error } => self.render_history(loading, error, cx),
            Row::User { item, agent } => {
                let Some(turn) = detail.items.get(item) else {
                    return div().into_any_element();
                };
                // `UserMessageContent`: the message a workflow's thread opens with is its plan.
                if let Some(opening) = self
                    .workflow_opening(cx)
                    .filter(|o| turn.str("messageId") == Some(o.message_id.as_str()))
                {
                    let preamble = tl::lifecycle::user_preamble(turn, cx);
                    let find = self.find_marks(turn, cx);
                    let block = tl::workflow::opening_block(&self.timeline_ctx(cx), &opening, find, cx);
                    return Self::lane(v_flex().children(preamble).child(block), 16.);
                }
                if let Some(automation) = automation::presentation(&turn.raw) {
                    return self.render_automation(turn, automation, cx);
                }
                let text = turn.text().to_owned();
                if agent {
                    let chip = h_flex().justify_end().child(
                        h_flex()
                            .h(px(36.))
                            .px_3()
                            .gap_1p5()
                            .rounded_full()
                            .bg(extra.message_surface)
                            .tw_sm()
                            .child(
                                lucide(Lucide::MessagesSquare)
                                    .size(px(16.))
                                    .text_color(theme.muted_foreground),
                            )
                            .child(div().text_color(theme.muted_foreground).child(t_ctx("Agent", "sender of a message from another agent")))
                            .child(
                                div()
                                    .max_w(px(320.))
                                    .truncate()
                                    .text_color(theme.foreground)
                                    .child(text),
                            )
                            .child(
                                lucide(Lucide::ChevronDown)
                                    .size(px(14.))
                                    .text_color(theme.muted_foreground),
                            ),
                    );
                    return Self::lane(chip, 16.);
                }
                let actions = self.render_user_actions(turn, &text, cx);
                let preamble = tl::lifecycle::user_preamble(turn, cx);
                // `stripAttachmentOnlyBootstrapPrompt`: media sent without words has no bubble.
                let words = !text.trim().is_empty() && text != commands::ATTACHMENT_ONLY_PROMPT;
                let media = self.user_media(turn, words, window, cx);
                let audio_only = !words && media.is_none();
                let audio = crate::ui::media::audio_chip::message_audio(&turn.raw, audio_only, window, cx);
                let audio_only = audio_only && audio.is_some();
                let media_only = media.is_some() && !words && audio.is_none();
                let media_above = media.is_some() && words;
                let bubble = v_flex()
                    .items_end()
                    .group("user-message")
                    .children(media.map(|media| {
                        h_flex()
                            .max_w(relative(0.8))
                            .justify_end()
                            .when(words, |d| d.mb_1())
                            .child(media)
                    }))
                    .when(!media_only, |d| d.child(
                        div()
                            .max_w(relative(0.8))
                            .when(!audio_only, |d| d.p_3().bg(extra.message_surface))
                            .rounded(px(16.))
                            .when(media_above, |d| d.rounded_tr(px(6.)))
                            .tw_sm()
                            .line_height(relative(1.625))
                            .text_color(extra.message_foreground)
                            .children(audio)
                            .when(!audio_only, |d| d.child(
                                super::markdown::user_markdown(
                                    format!("msg-{}", turn.id),
                                    &text,
                                    &self.user_chips(turn, &text, cx),
                                )
                                .find(self.find_marks(turn, cx))
                                .place(self.place(cx)),
                            )),
                    ))
                    .child(actions);
                Self::lane(v_flex().children(preamble).child(bubble), 16.)
            }
            Row::Assistant { item, footer } => {
                let Some(turn) = detail.items.get(item) else {
                    return div().into_any_element();
                };
                let text = turn.text().to_owned();
                let group: SharedString = format!("assistant-{}", turn.id).into();
                let meta = footer.then(|| self.render_assistant_meta(turn, &group, cx));
                let body = v_flex()
                    .group(group.clone())
                    .px_1()
                    .py_0p5()
                    .child(
                        div()
                            .tw_sm()
                            .line_height(relative(1.625))
                            .text_color(theme.foreground.opacity(crate::theme::markdown_alpha(cx)))
                            .child(if text.trim().is_empty() && !turn.streaming() {
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child(t("(empty response)"))
                                    .into_any_element()
                            } else {
                                Self::markdown(format!("msg-{}", turn.id), &text, cx)
                                    .find(self.find_marks(turn, cx))
                                    .place(self.place(cx))
                                    .streaming(turn.streaming())
                                    .into_any_element()
                            }),
                    )
                    .children(meta);
                Self::lane(body, if footer { 16. } else { 8. })
            }
            Row::Plan { item } => {
                let Some(turn) = detail.items.get(item) else {
                    return div().into_any_element();
                };
                let ctx = self.timeline_ctx(cx);
                let find = self.find_marks(turn, cx);
                Self::lane(tl::plan::render(&ctx, turn, find, window, cx), 16.)
            }
            Row::Work(entry) => {
                if let Some(page) = detail
                    .items
                    .get(entry.item)
                    .and_then(|turn| self.html_render(turn, window, cx))
                {
                    let page = div().px_1().child(page);
                    return match self.html_lane.get() {
                        // `.html-preview-lane`: wider than the lane, centered on it while that fits.
                        Some((width, offset)) => Self::lane(
                            div().w(px(width)).ml(px(offset)).child(page),
                            16.,
                        ),
                        None => Self::lane(page, 16.),
                    };
                }
                let element = self.render_entry(&entry, detail, false, window, cx);
                Self::lane(element, 6.)
            }
            Row::WorkGroup {
                key,
                summary,
                icon,
                at_ms,
                expanded,
                entries,
            } => {
                let toggle_key = key.clone();
                let header = h_flex()
                    .id(SharedString::from(format!("group-{key}")))
                    .min_h(px(24.))
                    .gap(px(6.))
                    .px_0p5()
                    .py_0p5()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .tw_sm()
                    .hover(|l| l.bg(theme.accent.opacity(0.5)))
                    .child(
                        div()
                            .size(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                lucide(work_icon(icon))
                                    .size(px(16.))
                                    .text_color(extra.icon_muted),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(extra.secondary_label)
                            .child(summary.text()),
                    )
                    .child(
                        lucide(if expanded {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size(px(12.))
                        .text_color(extra.icon_muted.opacity(0.7)),
                    )
                    .child(div().flex_1())
                    .child(
                        super::timeline::row_timestamp(SharedString::from(format!("group-time-{key}")), at_ms, cx)
                            .tw_xs()
                            .text_color(theme.muted_foreground),
                    )
                    .on_click(move |_, _, cx: &mut App| {
                        let stores = Stores::get(cx);
                        stores
                            .thread
                            .update(cx, |store, cx| store.toggle_group(&toggle_key, cx));
                    });
                let body = expanded.then(|| {
                    div()
                        .id(SharedString::from(format!("group-body-{key}")))
                        .max_h(px(288.))
                        .overflow_y_scroll()
                        .children(
                            entries
                                .iter()
                                .map(|e| self.render_entry(e, detail, true, window, cx))
                                .collect::<Vec<_>>(),
                        )
                });
                Self::lane(v_flex().child(header).children(body), 6.)
            }
            Row::WorkLive {
                label,
                thought,
                icon,
            } => {
                let live = v_flex()
                    .when_some(thought, |v, thought| {
                        v.child(
                            h_flex()
                                .min_h(px(24.))
                                .gap(px(6.))
                                .px_0p5()
                                .tw_sm()
                                .text_color(theme.muted_foreground)
                                .child(
                                    div()
                                        .size(px(24.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            lucide(Lucide::Brain)
                                                .size(px(16.))
                                                .text_color(extra.icon_muted),
                                        ),
                                )
                                .child(div().min_w_0().truncate().child(thought)),
                        )
                    })
                    .child(
                        h_flex()
                            .min_h(px(24.))
                            .gap(px(6.))
                            .px_0p5()
                            .tw_sm()
                            .child(
                                div()
                                    .size(px(24.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        lucide(work_icon(icon))
                                            .size(px(16.))
                                            .text_color(extra.icon_muted),
                                    ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.foreground.opacity(0.7))
                                    .child(label.text()),
                            ),
                    );
                Self::lane(live, 6.)
            }
            Row::Event { item, members } => {
                let Some(turn) = detail.items.get(item) else {
                    return div().into_any_element();
                };
                let ctx = self.timeline_ctx(cx);
                let element = match turn.kind.as_str() {
                    "secret_request" => Some(tl::requests::secret(&ctx, turn, window, cx)),
                    "feedback_request" => Some(tl::requests::feedback(&ctx, turn, cx)),
                    "handoff_request" => Some(tl::requests::handoff(&ctx, turn, cx)),
                    "link_request" => Some(tl::link::render(&ctx, turn, cx)),
                    "subagent" if members.len() > 1 => {
                        let group: Vec<&crate::model::thread::TurnItem> =
                            members.iter().filter_map(|i| detail.items.get(*i)).collect();
                        Some(tl::lifecycle::subagent_group(&ctx, detail, &turn.id, &group, cx))
                    }
                    _ => tl::lifecycle::render(&ctx, detail, turn, cx),
                };
                match element {
                    Some(element) => Self::lane(element, 8.),
                    None => div().into_any_element(),
                }
            }
            Row::WorktreeSetup { .. } => {
                let ctx = self.timeline_ctx(cx);
                let cards = self.cards.read(cx);
                let Some((_, snapshot)) = cards.worktree.clone() else {
                    return div().into_any_element();
                };
                let details_open = cards.worktree_details;
                let started = detail.runs.iter().any(|r| r.raw.get("startedAt").is_some_and(|v| !v.is_null()));
                let embedded = tl::worktree::agent_started(&snapshot) && started;
                Self::lane(tl::worktree::render(&ctx, &snapshot, embedded, details_open, cx), 8.)
            }
            Row::Footer { .. } => {
                let ctx = self.timeline_ctx(cx);
                let edit = self.queue_edit(cx);
                match tl::footer::render(&ctx, detail, &edit, cx) {
                    Some(footer) => Self::lane(footer, 0.),
                    None => div().into_any_element(),
                }
            }
            Row::Approval { request_id } => self.render_approval(&request_id, &thread_id, cx),
            Row::WorkingFor { started_ms } => {
                let label = match started_ms {
                    Some(start) => crate::i18n::t_fill("Working for <WorkingTimer/>", &[("WorkingTimer", &format_elapsed(now_ms() - start))]),
                    None => crate::i18n::t_jsx("Working..."),
                };
                Self::lane(
                    h_flex()
                        .h(px(36.))
                        .pt_1()
                        .pb_2()
                        .border_b_1()
                        .border_color(theme.border.opacity(0.6))
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(label),
                    6.,
                )
            }
            Row::Thinking { label } => Self::lane(
                h_flex()
                    .min_h(px(24.))
                    .gap(px(6.))
                    .px_0p5()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                lucide(Lucide::Brain)
                                    .size(px(16.))
                                    .text_color(extra.icon_muted),
                            ),
                    )
                    .child(div().min_w_0().truncate().child(label.text())),
                6.,
            ),
            Row::TurnFold {
                run_id,
                label,
                expanded,
                at_ms,
                deferred,
                work_error,
            } => {
                // `TurnFoldTimelineRow`: a `px-1` button under a hairline, `pt-1 pb-2`, and the
                // skeleton while the work it opened loads.
                let foreground = theme.foreground;
                let label = if work_error {
                    format!("{} · {}", label.text(), crate::i18n::t("Couldn't load work. Click to retry."))
                } else {
                    label.text()
                };
                let loading = expanded && !deferred.is_empty() && !work_error;
                let view = cx.entity().downgrade();
                let fold = v_flex()
                    .pt_1()
                    .pb_2()
                    .pr_0p5()
                    .border_b_1()
                    .border_color(theme.border.opacity(0.6))
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("fold-{run_id}")))
                            .gap_1()
                            .child(
                                h_flex()
                                    .px_1()
                                    .gap_1()
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .tw_sm()
                                    .line_height(relative(1.625))
                                    .text_color(theme.muted_foreground)
                                    .hover(move |f| f.text_color(foreground))
                                    .child(label)
                                    .child(
                                        lucide(if expanded {
                                            Lucide::ChevronDown
                                        } else {
                                            Lucide::ChevronRight
                                        })
                                        .size(px(14.)),
                                    ),
                            )
                            .child(div().flex_1())
                            .when(expanded, |f| {
                                let id = SharedString::from(format!("fold-time-{run_id}"));
                                f.child(super::timeline::row_timestamp(id, at_ms, cx).tw_xs())
                            })
                            .on_click(move |_, _, cx: &mut App| {
                                let _ = view.update(cx, |this, cx| this.click_fold(&run_id, expanded, cx));
                            }),
                    )
                    .when(loading, |f| f.child(Self::work_skeleton(cx)));
                Self::lane(fold, 6.)
            }
        }
    }

    /// The sent message's hover row (`TimelineUserMessageRow`'s `messageActions`): its time, then
    /// "Edit from here" where the thread can rewind to before it, "Copy message" and "Copy prompt
    /// link".
    /// `AutomationMessageRow`: automation prompts are long, repeated runbooks, so a folded
    /// bubble keeps them out of the way.
    fn render_automation(
        &self,
        turn: &crate::model::thread::TurnItem,
        automation: automation::Automation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let extra = theme::extra(cx);
        // Find's active match inside the fold opens it (`beforematch`).
        let revealed = self
            .find
            .view
            .as_ref()
            .and_then(|view| view.active.as_ref())
            .is_some_and(|active| active.entry_id == entry_id(turn));
        let expanded = self.expanded_automations.contains(&turn.id) || revealed;
        let summary = automation::summary(&self.stores, &automation, cx);
        let item_id = turn.id.clone();
        let header = automation::folded_header(SharedString::from(format!("automation-{}", turn.id)), summary, expanded, cx)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_automation(&item_id, cx)));
        let body = expanded.then(|| {
            div()
                .id(SharedString::from(format!("automation-body-{}", turn.id)))
                .px_3()
                .pb_3()
                .when(self.find.view.is_none(), |d| d.max_h(px(384.)).overflow_y_scroll())
                .tw_sm()
                .line_height(relative(1.625))
                .child(
                    super::markdown::user_markdown(
                        format!("msg-{}", turn.id),
                        &automation.text,
                        &self.user_chips(turn, &automation.text, cx),
                    )
                    .find(self.find_marks(turn, cx))
                    .place(self.place(cx)),
                )
        });
        let bubble = v_flex()
            .min_w_0()
            .max_w(relative(0.8))
            .when(expanded, |d| d.w(relative(0.8)))
            .rounded(px(16.))
            .bg(extra.message_surface)
            .text_color(extra.message_foreground)
            .child(header)
            .children(body);
        let actions = expanded.then(|| self.render_user_actions_with(turn, &automation.text, automation.task_id.clone(), cx));
        let preamble = tl::lifecycle::user_preamble(turn, cx);
        Self::lane(
            v_flex()
                .children(preamble)
                .child(v_flex().items_end().gap_1().group("user-message").child(bubble).children(actions)),
            16.,
        )
    }

    fn render_user_actions(
        &self,
        turn: &crate::model::thread::TurnItem,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        self.render_user_actions_with(turn, text, None, cx)
    }

    /// The message's hover actions, led by "Open automation" for a scheduled task's.
    fn render_user_actions_with(
        &self,
        turn: &crate::model::thread::TurnItem,
        text: &str,
        task: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let plain = crate::model::prompt::labeled_text(text);
        let link = crate::model::prompt::prompt_link(&plain);
        let time = super::timeline::row_timestamp(SharedString::from(format!("user-time-{}", turn.id)), turn.started_ms(), cx);
        let copy = |id: String, icon: Lucide, label: String, value: String, cx: &App| {
            icon_button(SharedString::from(id), icon, 24., 12., cx)
                .tooltip(tip(label))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
                })
        };
        let revert = self.revert_turn_count(turn, cx).map(|turn_count| {
            let disabled = self.reverting || self.thread.read(cx).detail.active_run().is_some();
            let item_id = turn.id.clone();
            let accent = theme.accent;
            div()
                .id(SharedString::from(format!("edit-from-{}", turn.id)))
                .size(px(24.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .tooltip(tip(t("Edit from here")))
                .child(lucide(Lucide::Pencil).size(px(12.)).text_color(if disabled {
                    theme.background.blend(extra.icon_muted.opacity(0.64))
                } else {
                    extra.icon_muted
                }))
                .when(!disabled, |b| {
                    b.cursor_pointer()
                        .hover(move |b| b.bg(accent))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_from_here(&item_id, turn_count, window, cx)
                        }))
                })
        });
        h_flex()
            .mt_1()
            .mr_1()
            .gap_2()
            .justify_end()
            .invisible()
            .group_hover("user-message", |d| d.visible())
            .tw_xs()
            .text_color(theme.muted_foreground)
            .children(task.map(|task| {
                let stores = self.stores.clone();
                div()
                    .id(SharedString::from(format!("open-automation-{}", turn.id)))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(crate::i18n::t_jsx("Open automation"))
                    .on_click(move |_, _, cx| crate::ui::settings::scheduled::open_task_link(&stores, task.clone(), cx))
            }))
            .child(time)
            .child(
                h_flex()
                    .gap_0p5()
                    .children(revert)
                    .child(copy(
                        format!("copy-{}", turn.id),
                        Lucide::Copy,
                        t("Copy message"),
                        text.to_owned(),
                        cx,
                    ))
                    .children(link.map(|link| {
                        copy(
                            format!("copy-link-{}", turn.id),
                            Lucide::Link,
                            t("Copy prompt link"),
                            link,
                            cx,
                        )
                    })),
            )
    }

    /// `revertTurnCount`, where the provider can roll its conversation back.
    fn revert_turn_count(&self, turn: &crate::model::thread::TurnItem, cx: &App) -> Option<i64> {
        if !self.supports_rollback(cx) {
            return None;
        }
        self.revert_counts.get(&turn.id).copied()
    }

    /// `supportsConversationRollback`: the provider running the conversation does not say no.
    fn supports_rollback(&self, cx: &App) -> bool {
        let detail = &self.thread.read(cx).detail;
        let instance = detail
            .runs
            .iter()
            .rev()
            .find_map(|r| r.raw.get("providerInstanceId").and_then(Value::as_str))
            .or_else(|| {
                detail
                    .thread
                    .pointer("/modelSelection/instanceId")
                    .and_then(Value::as_str)
            });
        let config = &self.stores.config.read(cx).config;
        instance
            .and_then(|id| config.provider(id))
            .is_some_and(|p| p.raw.get("supportsConversationRollback") != Some(&Value::Bool(false)))
    }

    /// `onRevertToTurnCount` without a choice yet: refuses while a turn runs, else asks.
    fn edit_from_here(
        &mut self,
        item_id: &str,
        turn_count: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reverting {
            return;
        }
        if self.thread.read(cx).detail.active_run().is_some() {
            self.stores.notify_error(t("Interrupt the current turn before reverting checkpoints."), cx);
            return;
        }
        let thread = self.thread.read(cx);
        let worktree = thread
            .thread_id
            .as_deref()
            .and_then(|id| self.stores.shell.read(cx).shell.thread(id))
            .is_some_and(|t| t.worktree_path.is_some());
        let files = crate::model::rewind::restores_files(&thread.detail, turn_count, worktree);
        let view = cx.entity().downgrade();
        let item_id = item_id.to_owned();
        let on_choice = std::rc::Rc::new(move |restore_files: bool, window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.revert(&item_id, turn_count, restore_files, window, cx)
            });
        });
        let dialog = cx.new(|cx| RevertConfirm {
            files,
            on_choice,
            focus: cx.focus_handle(),
        });
        let focus = dialog.read(cx).focus.clone();
        super::details::overlay::open(dialog.into(), &focus, window, cx);
    }

    /// `rewindToMessage`: rolls the thread back to `turn_count`, then gives the message's text
    /// back to the composer.
    fn revert(
        &mut self,
        item_id: &str,
        turn_count: i64,
        restore_files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let thread = self.thread.read(cx);
        let Some(thread_id) = thread.thread_id.clone() else {
            return;
        };
        let detail = thread.detail.clone();
        let Some(turn) = detail.items.iter().find(|i| i.id == item_id) else {
            return;
        };
        let Some(checkpoint) = crate::model::rewind::find_checkpoint(&detail, turn_count) else {
            self.stores.notify_error(t("The thread has changed. Select a message to rewind again."), cx);
            return;
        };
        let command = json!({
            "type": "checkpoint.rollback",
            "restoreFiles": restore_files,
            "commandId": crate::client::new_id(),
            "threadId": thread_id,
            "scopeId": checkpoint.get("scopeId"),
            "checkpointId": checkpoint.get("id"),
        });
        let records: Vec<Value> = turn
            .raw
            .pointer("/context/records")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|r| matches!(r.get("kind").and_then(Value::as_str), Some("thread" | "environment")))
            .cloned()
            .collect();
        let kept: Vec<String> = records
            .iter()
            .filter_map(|r| r.get("contextId").and_then(Value::as_str).map(str::to_owned))
            .collect();
        let prompt = crate::model::prompt::recallable_prompt(turn.text(), &kept);
        let referenced = crate::model::prompt::context_ids(&prompt);
        let records: Vec<Value> = records
            .into_iter()
            .filter(|r| {
                r.get("contextId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| referenced.iter().any(|r| r == id))
            })
            .collect();
        let reply = self
            .stores
            .client
            .call_with_reply("orchestration.dispatchCommand", command);
        self.reverting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.reverting = false;
                match result {
                    Ok(Ok(_)) => this.composer.update(cx, |composer, cx| {
                        composer.recall(prompt, records, window, cx)
                    }),
                    Ok(Err(error)) => this.stores.notify_error(error, cx),
                    Err(_) => this.stores.notify_error(t("Failed to revert thread state."), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `TimelineSystemDivider` for the parent link: "Context from" or "Subagent of" the parent,
    /// opening it from the main screen.
    fn render_context_divider(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(link) = self.parent_link(cx) else {
            return div().into_any_element();
        };
        let mut divider = tl::Divider::new("open-parent-thread", link.label)
            .icon(link.icon)
            .detail(tl::Detail::Text(link.detail));
        match link.open {
            Some(ParentOpen::Thread(parent)) => {
                let stores = self.stores.clone();
                divider = divider.action(link.action.clone(), move |_, cx| {
                    stores.navigate(Route::Thread(parent.clone()), cx)
                });
            }
            Some(ParentOpen::Run { environment_id, run_id }) => {
                divider = divider.action(link.action, move |_, cx| {
                    super::pages::workflows::open_run(environment_id.clone(), &run_id, cx)
                });
            }
            None => {}
        }
        Self::lane(div().pt_2().child(divider.render(cx)), 0.)
    }

    /// `AssistantMessageMeta`: copy, fork and the time, shown while the message is hovered.
    fn render_assistant_meta(
        &self,
        turn: &crate::model::thread::TurnItem,
        group: &SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let text = turn.text().to_owned();
        let replyable = !text.trim().is_empty();
        let streaming = turn.streaming();
        let thread_id = self.thread.read(cx).thread_id.clone();
        // A fork would promote the side chat, so an embedded one offers none.
        let run_id = turn.run_id.clone().filter(|_| !self.embedded);
        let title = thread_id
            .as_deref()
            .and_then(|id| self.stores.shell.read(cx).shell.thread(id))
            .map(|t| format!("{} fork", t.display_title()))
            .unwrap_or_else(|| "Fork".into());
        let time = crate::model::timestamp_ms(turn.str("updatedAt")).map(|at| {
            super::timeline::row_timestamp(SharedString::from(format!("assistant-time-{}", turn.id)), Some(at), cx)
        });
        h_flex()
            .mt_1p5()
            .gap_2()
            .tw_xs()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .when(!streaming && !text.trim().is_empty(), |h| {
                h.child(
                    icon_button(
                        SharedString::from(format!("copy-{}", turn.id)),
                        Lucide::Copy,
                        24.,
                        12.,
                        cx,
                    )
                    .tooltip(tip(t("Copy message")))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                    }),
                )
            })
            .when_some(thread_id.zip(run_id), |h, (thread_id, run_id)| {
                let stores = self.stores.clone();
                h.child(
                    icon_button(
                        SharedString::from(format!("fork-{}", turn.id)),
                        Lucide::GitFork,
                        24.,
                        12.,
                        cx,
                    )
                    .tooltip(tip(t("Fork from this response")))
                    .on_click(move |_, _, cx| {
                        let target = crate::client::new_id();
                        stores.dispatch(commands::fork_from_run(&thread_id, &target, &run_id, &title));
                        // `waitForThreadShell`: open the fork once its shell reaches this client.
                        let stores = stores.clone();
                        cx.spawn(async move |cx| {
                            for _ in 0..100 {
                                let ready = cx
                                    .update(|cx| stores.shell.read(cx).shell.thread(&target).is_some());
                                if ready {
                                    cx.update(|cx| {
                                        stores.navigate(Route::Thread(target.clone()), cx)
                                    });
                                    return;
                                }
                                cx.background_executor()
                                    .timer(Duration::from_millis(100))
                                    .await;
                            }
                            cx.update(|cx| {
                                stores.notify_error(
                                    t("The fork was created, but its thread data did not reach this client. Reconnect and try opening it from the sidebar."),
                                    cx,
                                )
                            });
                        })
                        .detach();
                    }),
                )
            })
            .when(!streaming && replyable, |h| {
                h.child(self.render_reply_button(turn, cx))
            })
            .when_some(time.filter(|_| !streaming), |h, time| {
                h.child(div().text_color(theme.muted_foreground).child(time))
            })
    }

    /// `AssistantReplyButton`: attaches the response's opening to the next message.
    fn render_reply_button(
        &self,
        turn: &crate::model::thread::TurnItem,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let text = turn.text().to_owned();
        let item_id = turn.id.clone();
        let message_id = turn.str("messageId").unwrap_or(&turn.id).to_owned();
        icon_button(
            SharedString::from(format!("reply-{}", turn.id)),
            Lucide::Reply,
            24.,
            12.,
            cx,
        )
        .tooltip(tip(t("Reply to this response")))
        .on_click(cx.listener(move |this, _, window, cx| {
            let Some(thread_id) = this.thread.read(cx).thread_id.clone() else {
                return;
            };
            let environment = this
                .stores
                .config
                .read(cx)
                .config
                .raw
                .pointer("/environment/environmentId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let rendered = super::markdown::rendered_text(&text);
            let Some(opening) = crate::model::prompt::message_opening(&rendered, &text) else {
                return;
            };
            let citation =
                crate::model::prompt::citation(&environment, &thread_id, &message_id, opening);
            let record = crate::model::prompt::response_record(citation, &item_id);
            this.composer
                .update(cx, |composer, cx| composer.reply_to(record, window, cx));
        }))
    }

    /// What a sent message's chips resolve against (`UserMessageBody`'s skills and records).
    fn user_chips(
        &self,
        turn: &crate::model::thread::TurnItem,
        text: &str,
        cx: &App,
    ) -> super::markdown::UserChips {
        let mut chips = super::markdown::UserChips::default();
        if text.contains(crate::model::prompt::is_currency_symbol) {
            chips.skills = self.composer.read(cx).skill_labels(cx);
        }
        if text.contains("model:") {
            let config = &self.stores.config.read(cx).config;
            for provider in &config.providers {
                for model in &provider.models {
                    let mention =
                        crate::model::prompt::model_mention(&provider.instance_id, &model.slug);
                    if text.contains(&mention) {
                        chips.models.push((
                            (provider.instance_id.clone(), model.slug.clone()),
                            super::model_picker::model_display_name(
                                &model.name,
                                model.sub_provider.as_deref(),
                            ),
                            provider.driver.clone(),
                        ));
                    }
                }
            }
        }
        let shell = &self.stores.shell.read(cx).shell;
        for record in turn
            .raw
            .pointer("/context/records")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let field = |key: &str| record.get(key).and_then(Value::as_str);
            let Some(context_id) = field("contextId") else {
                continue;
            };
            match field("kind") {
                Some("thread") => {
                    let thread = field("threadId").and_then(|id| shell.thread(id));
                    let title = thread
                        .map(|t| t.title.trim())
                        .filter(|t| !t.is_empty())
                        .or(field("title"))
                        .unwrap_or_default()
                        .to_owned();
                    let project = thread
                        .and_then(|t| shell.project(&t.project_id))
                        .map(|p| p.title.clone());
                    chips.threads.push((context_id.to_owned(), title, project));
                }
                Some("response") => {
                    if let Some(opening) =
                        record.pointer("/citation/text").and_then(Value::as_str)
                    {
                        chips
                            .responses
                            .push((context_id.to_owned(), opening.to_owned()));
                    }
                    if let Some(citation) = record.get("citation") {
                        chips
                            .response_citations
                            .push((context_id.to_owned(), citation.to_string()));
                    }
                }
                _ => {}
            }
        }
        chips
    }

    /// `TimelinePendingApprovalRow.tsx`.
    fn render_approval(
        &self,
        request_id: &str,
        thread_id: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let detail = self.thread.read(cx).detail.clone();
        let pending = detail.pending_requests();
        let Some(pending) = pending.into_iter().find(|p| p.request.id == request_id) else {
            return div().into_any_element();
        };
        let approval = tl::approval::Approval::from(thread_id, pending.request, pending.item);
        let ctx = self.timeline_ctx(cx);
        Self::lane(tl::approval::row(&ctx, &approval, cx), 8.)
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let route = self.stores.nav.read(cx).view().clone();
        let shell = &self.stores.shell.read(cx).shell;
        let (project, title) = match &route {
            Route::Thread(id) => {
                let thread = shell.thread(id);
                (
                    thread
                        .and_then(|t| shell.project(&t.project_id))
                        .map(|p| p.title.clone())
                        .unwrap_or_default(),
                    thread
                        .map(|t| t.display_title().to_owned())
                        .unwrap_or_default(),
                )
            }
            Route::Draft { project_id } => (
                project_id
                    .as_deref()
                    .and_then(|id| shell.project(id))
                    .or_else(|| shell.default_project())
                    .map(|p| p.title.clone())
                    .unwrap_or_default(),
                t("New thread"),
            ),
            Route::Settings | Route::Page(_) => (String::new(), t("Settings")),
        };
        // The header is the title bar: it drags the window, and its controls stop short of the
        // native caption buttons (`--workspace-controls-right`).
        super::chrome::drag_area(h_flex().id("chat-header"))
            .h(px(top_bar()))
            .flex_none()
            .pl_5()
            .pr(px(if self.panel_owns_titlebar(window, cx) {
                12.
            } else {
                super::chrome::CONTROLS_RIGHT
            }))
            .gap_3()
            .tw_sm()
            .font_weight(FontWeight::MEDIUM)
            .when(!project.is_empty(), |h| {
                h.child(
                    h_flex()
                        .gap_1p5()
                        .text_color(theme.muted_foreground)
                        .child(project_badge(&project, 14., cx))
                        .child(project.clone()),
                )
                .child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme::extra(cx).icon_muted)
                        .child(tracked("/", 0.)),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.foreground)
                    .child(title),
            )
            .child(div().flex_1())
            .child(self.render_panel_toggles(window, cx))
    }

    /// `resolveThreadDetailsCardLayout`: the card floats inline only when the canvas keeps a
    /// 640px chat lane beside it; otherwise its toggle opens it as a popover.
    fn details_inline(&self, window: &Window, cx: &App) -> bool {
        details::inline_placement(details::Canvas::measure(&self.stores, window, cx)).is_some()
    }

    /// The open inline card's place on the canvas.
    fn inline_card(&self, window: &Window, cx: &App) -> Option<details::Placement> {
        let key = self.stores.nav.read(cx).view().panel_key();
        details::inline_placement(details::Canvas::measure(&self.stores, window, cx))
            .filter(|_| self.stores.layout.read(cx).details_open(&key, true))
    }

    /// `--chat-lane-inset-end`: the extra end padding that keeps the timeline and composer lanes
    /// clear of the inline card.
    fn chat_inset(&self, window: &Window, cx: &App) -> Pixels {
        if self.embedded {
            return px(0.);
        }
        let canvas = details::Canvas::measure(&self.stores, window, cx);
        let card = details::chat_inset_end(canvas, self.inline_card(window, cx));
        let player = super::right_panel::browser::chat_inset(&self.stores, window, cx);
        px(player.map_or(card, |player| player.max(card)))
    }

    /// `chat/PanelLayoutControls.tsx`: thread details, terminal drawer and right panel.
    fn render_panel_toggles(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inline = self.details_inline(window, cx);
        let key = self.stores.nav.read(cx).view().panel_key();
        let layout = self.stores.layout.read(cx);
        let details_open = layout.details_open(&key, inline);
        let toggle = |id: &'static str, icon: Lucide, label: String, pressed: bool| {
            super::right_panel::panel_toggle(id, icon, pressed, cx).tooltip(tip(label))
        };
        let stores = self.stores.clone();
        let details_key = key.clone();
        let details = toggle(
            "toggle-details",
            Lucide::SquareMenu,
            super::keys::titled(&t("Toggle thread details"), "threadPanel.toggle", cx),
            details_open,
        )
        .on_click(move |_, _, cx| {
            stores.layout.update(cx, |layout, cx| {
                layout.set_details_open(&details_key, inline, !details_open);
                cx.notify();
            })
        });
        let details = details.into_any_element();
        // `ThreadPanelHeaderControl`: while the inline panel owns the title bar, the window's
        // controls move over it and only the details toggle stays in this header.
        if self.panel_owns_titlebar(window, cx) {
            return h_flex().gap_1().child(details);
        }
        let [terminal, right] = super::right_panel::terminal_and_panel_toggles(&self.stores, cx);
        h_flex().gap_1().child(details).child(terminal).child(right)
    }

    /// `threadPanel.toggle`: the details card, inline or as the popover, as its toggle does.
    pub fn toggle_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let inline = self.details_inline(window, cx);
        let key = self.stores.nav.read(cx).view().panel_key();
        self.stores.layout.update(cx, |layout, cx| {
            let open = layout.details_open(&key, inline);
            layout.set_details_open(&key, inline, !open);
            cx.notify();
        });
    }

    fn panel_owns_titlebar(&self, window: &Window, cx: &App) -> bool {
        matches!(
            super::right_panel::placement(&self.stores, window, cx),
            Some(super::right_panel::Placement::Inline(_) | super::right_panel::Placement::Maximized)
        )
    }

    /// Files dropped anywhere on the conversation attach to the composer, under the web's
    /// `WorkspaceFileDropOverlay` while they are dragged over. The drag is followed by listeners
    /// rather than drag-over styles, which a cached view would not repaint.
    fn accept_files(&self, area: Div, cx: &mut Context<Self>) -> Div {
        let area = area
            .on_drag_move::<ExternalPaths>(cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                let over = event.bounds.contains(&event.event.position);
                if this.file_drag != over {
                    this.file_drag = over;
                    cx.notify();
                }
            }))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                this.file_drag = false;
                cx.notify();
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.file_drag = false;
                let paths = paths.paths().to_vec();
                this.composer
                    .update(cx, |composer, cx| composer.attach_paths(paths, window, cx));
                cx.notify();
            }));
        if !self.file_drag {
            return area;
        }
        let theme = cx.theme();
        let primary = theme.primary;
        area.child(
            div()
                .absolute()
                .inset_2()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(16.))
                .border_2()
                .border_dashed()
                .border_color(primary.opacity(0.6))
                .bg(primary.opacity(0.035))
                .child(
                    h_flex()
                        .gap_2()
                        .px_4()
                        .py(px(10.))
                        .rounded_full()
                        .border_1()
                        .border_color(primary.opacity(0.25))
                        .bg(theme.background.opacity(0.95))
                        .shadow_lg()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(lucide(Lucide::Paperclip).size(px(16.)).text_color(primary))
                        .child(crate::i18n::t_jsx("Drop files to attach")),
                ),
        )
    }

    /// The cached composer, in a slot as tall as it last laid out.
    fn composer_slot(&self, cx: &App) -> impl IntoElement + use<> {
        let height = self.composer.read(cx).height.get();
        self.composer
            .clone()
            .cached(StyleRefinement::default().w_full().h(height).flex_none())
    }

    /// `TimelineMinimap` over the gutter, from the header's top to the timeline's bottom.
    fn render_minimap(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.embedded {
            return None;
        }
        let detail = self.thread.read(cx).detail.clone();
        let mut items: Vec<super::minimap::Item> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(entry, Row::User { .. }))
            .map(|(row, _)| super::minimap::Item {
                row,
                user: String::new(),
                assistant: None,
                in_view: self.list.item_is_above_viewport(row) == Some(false)
                    && self.list.item_is_below_viewport(row) == Some(false),
            })
            .collect();
        // Only the hovered turn shows text, so only it is reduced to plain text.
        if let Some(item) = self.minimap_active.and_then(|index| items.get_mut(index)) {
            let next_user = self.rows[item.row + 1..]
                .iter()
                .position(|r| matches!(r, Row::User { .. }))
                .map_or(self.rows.len(), |offset| item.row + 1 + offset);
            if let Row::User { item: turn, .. } = &self.rows[item.row] {
                item.user = detail
                    .items
                    .get(*turn)
                    .map(|turn| super::minimap::plain_text(turn.text()))
                    .unwrap_or_default();
            }
            item.assistant = self.rows[item.row + 1..next_user]
                .iter()
                .rev()
                .find_map(|r| match r {
                    Row::Assistant { item, .. } => detail.items.get(*item),
                    _ => None,
                })
                .map(|turn| super::minimap::plain_text(turn.text()))
                .filter(|text| !text.is_empty());
        }
        if items.len() < super::minimap::MIN_ITEMS {
            return None;
        }
        let layout = self.stores.layout.read(cx);
        let viewport = window.viewport_size();
        let mut canvas = viewport.width;
        if layout.sidebar_open {
            canvas -= layout.sidebar_width;
        }
        canvas -= px(super::right_panel::inline_width(&self.stores, window, cx));
        let lane = px(lane_max(cx)).min(canvas - lane_gutter(window) * 2.);
        let side_gutter = (canvas - lane) / 2.;
        // A narrow gutter's minimap shows only while the pointer is over its hit strip.
        let visible = super::minimap::persistent(side_gutter) || self.minimap_active.is_some();
        let composer_height = self.composer.read(cx).height.get();
        let height = viewport.height
            - self
                .terminal
                .as_ref()
                .and_then(|terminal| terminal.read(cx).height(window, composer_height, cx))
                .unwrap_or_default();
        let rows: Vec<usize> = items.iter().map(|i| i.row).collect();
        let hover_view = cx.entity().downgrade();
        let select_view = cx.entity().downgrade();
        Some(
            super::minimap::render(
                &items,
                self.minimap_active,
                side_gutter,
                height,
                visible,
                move |index, cx| {
                    let _ = hover_view.update(cx, |this, cx| {
                        if this.minimap_active != index {
                            this.minimap_active = index;
                            cx.notify();
                        }
                    });
                },
                move |index, cx| {
                    let _ = select_view.update(cx, |this, cx| {
                        if let Some(row) = rows.get(index) {
                            this.list.scroll_to(ListOffset {
                                item_ix: *row,
                                offset_in_item: px(0.),
                            });
                            cx.notify();
                        }
                    });
                },
                cx,
            )
            .top(px(-top_bar()))
            .into_any_element(),
        )
    }

    /// The details card as a popover (`ThreadDetailsCard` in popover mode): the panel popup ends
    /// 4px in from the header's end and pads the card by 8px, so the card sits 8px under the
    /// header and 12px from the chat column's edge. A click outside dismisses it.
    fn details_popover(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let details = self.details.clone()?;
        let key = self.stores.nav.read(cx).view().panel_key();
        let open = !self.details_inline(window, cx)
            && self.stores.layout.read(cx).details_open(&key, false);
        if !open {
            return None;
        }
        let stores = self.stores.clone();
        Some(
            deferred(
                div()
                    .id("details-popover-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        stores.layout.update(cx, |layout, cx| {
                            layout.set_details_open(&key, false, false);
                            cx.notify();
                        })
                    })
                    .child(
                        div()
                            .id("details-popover")
                            .absolute()
                            .top(px(top_bar() + 8.))
                            .right(px(details::CARD_GAP))
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(details),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// The chat column with the inline details card floating over the canvas's top end; the
    /// chat lanes make room for it through `chat_inset`.
    fn with_details(&self, column: impl IntoElement, window: &Window, cx: &App) -> AnyElement {
        let card = self
            .details
            .clone()
            .and_then(|details| Some((details, self.inline_card(window, cx)?)));
        // `ThreadFind`: over the canvas's top end, `top-3 right-3`, above the details card.
        let find_bar = self
            .find_bar
            .clone()
            .filter(|_| self.find.view.is_some())
            .map(|bar| {
                let canvas = details::Canvas::measure(&self.stores, window, cx);
                bar.cached(
                    StyleRefinement::default()
                        .absolute()
                        .top(px(thread_find::INSET))
                        .right(px(thread_find::INSET))
                        .w(px(thread_find::bar_width(canvas.width)))
                        .h(px(thread_find::RESERVED_HEIGHT - thread_find::INSET)),
                )
            });
        v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(column)
            .when_some(card, |area, (details, card)| {
                let size = details.read(cx).card_size(window, cx);
                area.child(
                    details.cached(
                        StyleRefinement::default()
                            .absolute()
                            .top(px(card.y))
                            .right(px(details::CARD_GAP))
                            .w(size.width)
                            .h(size.height),
                    ),
                )
            })
            .children(find_bar)
            .into_any_element()
    }

    fn render_empty_state(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let thread = self.thread.read(cx);
        if !thread.detail.loaded {
            return Some(div().flex_1().into_any_element());
        }
        self.rows.is_empty().then(|| {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(crate::i18n::t_jsx("Send a message to start the conversation."))
                .into_any_element()
        })
    }
}

impl ChatView {
    /// The draft: the composer sits 5rem above the middle of the conversation area
    /// (`data-chat-composer-overlay`), with `DraftHeroHeadline.tsx` 1rem above it.
    fn render_draft(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.stores.shell.read(cx).shell.projects.is_empty() {
            return self.render_no_projects(cx);
        }
        let viewport = window.viewport_size();
        let area = viewport.height - px(top_bar());
        // `[@media(max-height:34rem)]` drops the composer to 12rem above the bottom.
        let lead = if viewport.height * window.zoom() <= px(544.) {
            area - px(192.)
        } else {
            area / 2. - px(80.)
        }
        .max(px(0.));
        let gutter = lane_gutter(window);
        let column = v_flex()
            .size_full()
            .child(div().flex_none().h(lead))
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .justify_center()
                    .pl(gutter)
                    .pr(gutter + self.chat_inset(window, cx))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .max_w(px(lane_max(cx)))
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom(relative(1.))
                                    .when(super::composer::stash::count(cx) == 0, |d| d.pb_4())
                                    .child(self.render_hero(window, cx)),
                            )
                            .child(self.composer_slot(cx)),
                    ),
            );
        let column = self.accept_files(column.relative(), cx);
        v_flex()
            .relative()
            .flex_1()
            .size_full()
            .min_w_0()
            .child(self.render_header(window, cx))
            .child(self.with_details(column, window, cx))
            .children(self.details_popover(window, cx))
            .into_any_element()
    }

    /// `DraftHeroHeadline.tsx` and `DraftHeroProjectHeading.tsx`.
    fn render_hero(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let shell = &self.stores.shell.read(cx).shell;
        let config = &self.stores.config.read(cx).config;
        let connected = matches!(
            self.stores.shell.read(cx).connection,
            crate::state::Connection::Connected
        );
        let scratch_root = config
            .raw
            .get("scratchWorkspaceRoot")
            .and_then(Value::as_str)
            .filter(|_| connected)
            .map(str::to_owned);
        let project = match self.stores.nav.read(cx).view() {
            Route::Draft { project_id } => project_id
                .as_deref()
                .and_then(|id| shell.project(id))
                .or_else(|| shell.default_project())
                .cloned(),
            _ => None,
        };
        // `isScratchProject`.
        let is_scratch = project.as_ref().is_some_and(|p| {
            p.is_scratch == Some(true)
                || scratch_root
                    .as_deref()
                    .is_some_and(|root| same_path(&p.workspace_root, root))
        });
        let viewport = window.viewport_size();
        let short = viewport.height * window.zoom() <= px(448.);
        let (size, leading) = if super::chrome::media_width(window) >= px(640.) {
            (px(30.), px(36.))
        } else {
            (px(24.), px(32.))
        };
        let heading = |text: String| {
            div()
                .text_size(size)
                .line_height(leading)
                .text_color(theme.foreground)
                .child(tracked(text, TIGHT))
        };
        let picker = |label: SharedString, size: Pixels, em: f32| {
            div()
                .id("draft-project-picker")
                .flex_none()
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .text_size(size)
                .text_color(theme.foreground)
                .hover(move |s| {
                    if size >= px(24.) {
                        s.text_decoration_2()
                    } else {
                        s.text_decoration_1()
                    }
                })
                .child(tracked(label, em).underline_offset(px(4.)))
        };
        let title = if is_scratch {
            v_flex()
                .w_full()
                .items_center()
                .when(!short, |h| h.child(heading(crate::i18n::t_jsx("What should we work on?"))))
        } else {
            let name: SharedString = project
                .as_ref()
                .map(|p| p.title.clone())
                .unwrap_or_else(|| t("Choose a project"))
                .into();
            // One sentence for translators; the picker goes where the placeholder was.
            let sentence = t_with("What should we build in {project}?", &[("project", "\u{e000}")]);
            let (before, after) = sentence.split_once('\u{e000}').unwrap_or((&sentence, ""));
            let (lead, suffix) = (before.trim().to_owned(), after.trim_end().to_owned());
            let inline = super::chrome::media_width(window) >= px(1024.) && {
                let font = |weight| Font {
                    weight,
                    ..font(theme.font_family.clone())
                };
                let width = super::tracked::width(&lead, font(FontWeight::NORMAL), size, TIGHT, window)
                    + px(8.)
                    + super::tracked::width(&name, font(FontWeight::MEDIUM), size, TIGHT, window)
                    + super::tracked::width(&suffix, font(FontWeight::NORMAL), size, TIGHT, window);
                width <= px(lane_max(cx)).min(viewport.width - px(top_bar()))
            };
            if inline {
                h_flex()
                    .w_full()
                    .justify_center()
                    .gap_2()
                    .text_size(size)
                    .line_height(leading)
                    .when(!short, |h| h.child(heading(lead)))
                    .child(
                        h_flex()
                            .child(picker(name, size, TIGHT))
                            .when(!short && !suffix.is_empty(), |h| h.child(heading(suffix))),
                    )
            } else {
                v_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .when(!short, |h| h.child(heading(t("What should we build?"))))
                    .child(div().line_height(px(24.)).child(picker(name, px(16.), 0.)))
            }
        };
        let subtitle = scratch_root.map(|_| {
            let content = if is_scratch {
                div()
                    .line_height(px(20.))
                    .child(picker(t("No project").into(), px(14.), 0.))
                    .into_any_element()
            } else {
                div()
                    .id("draft-start-scratch")
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .hover(|s| s.text_color(theme.foreground).underline())
                    .when_some(super::keys::label("chat.newWithoutProject", cx), |d, shortcut| {
                        d.tooltip(tip(shortcut))
                    })
                    .child(crate::i18n::t_jsx("or start without a project"))
                    .on_click(cx.listener(|this, _, _, cx| this.start_scratch(cx)))
                    .into_any_element()
            };
            h_flex()
                .mt_2()
                .h_6()
                .w_full()
                .justify_center()
                .tw_sm()
                .child(content)
        });
        v_flex()
            .w_full()
            .items_center()
            .child(title)
            .children(subtitle)
            .into_any_element()
    }

    /// `startScratch`: finds or creates the scratch project, then retargets the draft at it.
    fn start_scratch(&mut self, cx: &mut Context<Self>) {
        let reply = self.stores.client.call_with_reply("projects.ensureScratch", json!({}));
        let stores = self.stores.clone();
        cx.spawn(async move |_, cx| {
            let result = reply.recv().await;
            cx.update(|cx| match result {
                Ok(Ok(value)) => {
                    if let Some(id) = value.get("projectId").and_then(Value::as_str) {
                        stores.navigate(
                            Route::Draft {
                                project_id: Some(id.to_owned()),
                            },
                            cx,
                        );
                    }
                }
                Ok(Err(error)) => {
                    let toast = crate::state::Toast::error(t("Could not start without a project"))
                        .error_description(error);
                    stores.show_toast(toast, cx);
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    /// `NoProjectsHero.tsx`.
    fn render_no_projects(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        v_flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .text_size(px(30.))
                    .line_height(px(36.))
                    .text_color(theme.foreground)
                    .child(crate::i18n::t_jsx("What should we work on?")),
            )
            .child(
                div()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(t("Add a project to start your first thread.")),
            )
            .child(
                div()
                    .id("add-project-hero")
                    .mt_2()
                    .h(px(32.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .bg(theme.primary)
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.primary_foreground)
                    .cursor_pointer()
                    .child(crate::i18n::t_jsx("Add project"))
                    .on_click(|_, window, cx| super::add_project(window, cx)),
            )
            .into_any_element()
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug::render("chat");
        if !self.embedded && matches!(self.stores.nav.read(cx).view(), Route::Draft { .. }) {
            return self.render_draft(window, cx);
        }
        // Against the last frame's painted matches, before this frame paints new ones.
        self.reveal_find(window, cx);
        self.reveal_citation(window, cx);
        self.find.probe.clear();
        let view = cx.entity().downgrade();
        // Above the composer, so the timeline keeps clear of both.
        let child_approvals = (!self.embedded)
            .then(|| self.child_approvals.render(&self.timeline_ctx(cx), cx))
            .flatten();
        let composer_height = self.composer.read(cx).height.get() + self.child_approvals.height.get();
        let background = cx.theme().background;
        let inset = self.chat_inset(window, cx);
        let canvas = (!self.embedded).then(|| details::Canvas::measure(&self.stores, window, cx));
        let canvas_width = match canvas {
            Some(canvas) => canvas.width,
            None => embedded_width(&self.stores, window, cx),
        };
        let lane_max = lane_max(cx);
        LANE_NOW.set(lane_max);
        self.lane_width.set(
            (px(canvas_width) - inset - px(2. * LANE_GUTTER)).clamp(px(0.), px(lane_max)),
        );
        self.html_lane.set(canvas.and_then(|canvas| {
            details::html_preview_lane(
                canvas,
                self.inline_card(window, cx),
                f32::from(inset),
                f32::from(self.lane_width.get()),
                html_preview_max(cx),
            )
        }));
        // The divider stands in for the header-height fade (`listHeaderLeadingContent`).
        let divider = self.shows_divider();
        // `MessagesTimeline`: the list runs under the composer, which floats over its end, and
        // starts below a header-height fade (`topbar-scroll-fade`).
        let timeline = self.render_empty_state(cx).unwrap_or_else(|| {
            list(self.list.clone(), move |index, window, cx| {
                view.upgrade()
                    .map(|view| view.update(cx, |this, cx| this.render_row(index, window, cx)))
                    .unwrap_or_else(|| div().into_any_element())
            })
            .size_full()
            .when(!divider, |list| list.pt(px(TOP_FADE)))
            .pr(inset)
            .pb(composer_height + px(16.))
            .into_any_element()
        });
        let minimap = self.render_minimap(window, cx);
        let cite = self.render_cite(window, cx);
        let conversation = div()
            .relative()
            .flex_1()
            // A flex item's automatic minimum height is its content; the list must shrink.
            .min_h_0()
            .child(timeline)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom(composer_height + px(16.))
                    .child(self.cite.probe()),
            )
            // In the capture phase: the window's text selection takes these as they bubble.
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.cite_pressed(event.position, event.button == MouseButton::Left, cx)
            }))
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, window, cx| {
                if event.button == MouseButton::Left {
                    this.cite_released(event.position, event.click_count > 1, window, cx)
                }
            }))
            .children(cite)
            .when(!self.embedded, |c| c.child(top_fade(background)))
            .when(!self.embedded, |c| {
                let host = cx.entity_id();
                c.children(super::right_panel::browser::render_mini_player(&self.stores, composer_height, host, cx))
            })
            .child(super::widgets::scrollbar("timeline-scrollbar", &self.list, cx))
            .children(minimap)
            .when(!self.embedded, |c| {
                c.children(super::banner_lane::render(&self.stores, cx.entity_id(), inset, cx))
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .pr(inset)
                    .children(child_approvals.map(|approvals| {
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .px(lane_gutter(window))
                            .child(div().w_full().max_w(px(lane_max)).child(approvals))
                    }))
                    .child(self.composer_slot(cx)),
            );
        let conversation = self.accept_files(conversation, cx);
        let column = v_flex().size_full().child(conversation);
        if self.embedded {
            return v_flex()
                .relative()
                .flex_1()
                .size_full()
                .min_w_0()
                .child(column)
                .into_any_element();
        }
        // `ChatTerminalDrawers` sits below the canvas, spanning the details card too. Panel
        // animations ease its row open from nothing (`grid-rows-[0fr]`) and closed again.
        let composer = self.composer.read(cx).height.get();
        let open_height = self
            .terminal
            .as_ref()
            .and_then(|terminal| terminal.read(cx).height(window, composer, cx));
        if let Some(height) = open_height {
            self.drawer_height = height;
        }
        let scope = self.thread.read(cx).thread_id.clone().map(SharedString::from);
        let run = self.drawer_motion.update(
            open_height.is_some(),
            scope,
            |this: &mut Self| &mut this.drawer_motion,
            cx,
        );
        let drawer_height = self.drawer_height;
        let drawer = self
            .terminal
            .as_ref()
            .filter(|_| self.drawer_motion.present())
            .map(|terminal| {
                let view = terminal
                    .clone()
                    .cached(StyleRefinement::default().w_full().h(drawer_height).flex_none());
                match run {
                    None => view.into_any_element(),
                    Some(_) => super::motion::animate(
                        div().w_full().flex_none().overflow_hidden().h(drawer_height).child(view),
                        "drawer-motion",
                        run,
                        move |row, open| row.h(drawer_height * open),
                    ),
                }
            });
        v_flex()
            .relative()
            .flex_1()
            .size_full()
            .min_w_0()
            // `dismissFind`: Escape the composer leaves unhandled closes find.
            .on_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                if this.cite.dismiss() {
                    cx.notify();
                    return;
                }
                if this.find.view.is_none() {
                    cx.propagate();
                    return;
                }
                thread_find::store(cx).update(cx, |store, cx| store.close(cx));
                let input = this.composer.read(cx).input();
                input.update(cx, |state, cx| state.focus(window, cx));
            }))
            .child(self.render_header(window, cx))
            .child(self.with_details(column, window, cx))
            .children(drawer)
            .children(self.details_popover(window, cx))
            .into_any_element()
    }
}

/// The right panel's width, which an embedded side chat fills.
fn embedded_width(stores: &Stores, window: &Window, cx: &App) -> f32 {
    use super::right_panel::Placement;
    match super::right_panel::placement(stores, window, cx) {
        Some(Placement::Inline(width) | Placement::Sheet(width)) => width,
        Some(Placement::Maximized) => f32::from(window.viewport_size().width),
        None => 0.,
    }
}

/// `--workspace-titlebar-scroll-fade-height`.
const TOP_FADE: f32 = 24.;

/// `topbar-scroll-fade`: rows dissolve into the page as they scroll up under the header. The web
/// masks the list; over an opaque page that equals the page color fading out over 25px.
fn top_fade(background: Hsla) -> Div {
    // (offset, mask opacity) from the web gradient.
    const STOPS: [(f32, f32); 7] = [
        (0., 0.),
        (0.10, 0.10),
        (0.24, 0.30),
        (0.42, 0.58),
        (0.62, 0.82),
        (0.82, 0.96),
        (1., 1.),
    ];
    let height = TOP_FADE + 1.;
    div()
        .absolute()
        .top_0()
        .left_0()
        .right(px(6.))
        .h(px(height))
        .children(STOPS.windows(2).map(move |pair| {
            let ((from, from_mask), (to, to_mask)) = (pair[0], pair[1]);
            div().h(px((to - from) * height)).bg(linear_gradient(
                180.,
                linear_color_stop(background.opacity(1. - from_mask), 0.),
                linear_color_stop(background.opacity(1. - to_mask), 1.),
            ))
        }))
}

/// `parentThreadLink`: the divider that leads a thread which belongs to another.
struct ParentLink {
    label: String,
    detail: String,
    icon: Lucide,
    /// What the divider's action opens, when it opens something from here.
    open: Option<ParentOpen>,
    action: String,
}

enum ParentOpen {
    Thread(String),
    /// The workflow run the thread is a step of, on its environment.
    Run { environment_id: Option<String>, run_id: String },
}

/// What "Edit from here" targets depend on: items, the latest run, checkpoints and the
/// provider conversation.
type RevertKey = (
    usize,
    Option<(i64, String)>,
    usize,
    usize,
    usize,
    usize,
    usize,
    Option<Value>,
);

/// What a choice in the revert dialog does: `true` restores files too.
type RevertChoice = std::rc::Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// `RevertConfirmHost`: "Edit from here?" with the choice to undo the thread's file edits too.
struct RevertConfirm {
    /// A ready snapshot in an isolated worktree, which "Revert files too" can restore.
    files: bool,
    on_choice: RevertChoice,
    focus: FocusHandle,
}

impl Render for RevertConfirm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use super::dialog::{self, Variant};
        let close = |window: &mut Window, cx: &mut App| super::details::overlay::close(window, cx);
        let choose = |restore: bool| {
            let on_choice = self.on_choice.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                close(window, cx);
                on_choice(restore, window, cx);
            }
        };
        dialog::overlay("revert-confirm", cx)
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close(window, cx);
                }
            })
            .on_click(move |_, window, cx| close(window, cx))
            .child(
                dialog::popup("revert-popup", 512., cx)
                    .child(dialog::header(
                        crate::i18n::t_jsx("Edit from here?"),
                        Some(
                            crate::i18n::t_jsx("Rewind chat to before this message. Your prompt and attachments return to the composer. \u{201c}Revert files too\u{201d} also undoes your own edits.")
                                .into(),
                        ),
                        cx,
                    ))
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button("revert-cancel", None, crate::i18n::t_jsx("Cancel"), Variant::Outline, cx)
                                    .on_click(move |_, window, cx| close(window, cx)),
                            )
                            .child(
                                dialog::button_with(
                                    "revert-files",
                                    None,
                                    crate::i18n::t_jsx("Revert files too"),
                                    Variant::DestructiveOutline,
                                    self.files,
                                    cx,
                                )
                                .when(self.files, |b| b.on_click(choose(true))),
                            )
                            .child(
                                dialog::button(
                                    "revert-keep",
                                    None,
                                    crate::i18n::t_jsx("Revert and keep changes"),
                                    Variant::Primary,
                                    cx,
                                )
                                .on_click(choose(false)),
                            ),
                    ),
            )
    }
}
