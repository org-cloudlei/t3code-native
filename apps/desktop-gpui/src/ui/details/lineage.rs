//! The card's "Lineage" and "Side chats" sections: `chat/ThreadRelationshipsControl.tsx`'s
//! `ThreadRelationshipsPanel`, on `client-runtime/src/state/threadRelationships.ts`'s graph.
//! A row opens the related thread; a side chat opens as a tab of this thread's panel.

use crate::i18n::{t, t_ctx, t_with};
use super::{ROW, fill, icon};
use crate::model::Shell;
use crate::model::thread::ThreadDetail;
use crate::state::{Route, Stores, ToastKind};
use crate::ui::right_panel::side_chat::{INFO, SUCCESS};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;

/// How a row changes the sections' state.
pub(super) type Update = std::rc::Rc<dyn Fn(&mut App, &dyn Fn(&mut State))>;

/// `THREAD_LINEAGE_INITIAL_COUNT`, `THREAD_LINEAGE_PAGE_COUNT`.
const INITIAL_COUNT: usize = 6;
const PAGE_COUNT: usize = 12;
/// The list's `max-h-[13.5rem]`.
const LIST_MAX: f32 = 216.;
/// `ThreadDetailsSection`: `pt-2 pb-2.5`, and the `min-h-8 mb-1` heading.
const SECTION_PADDING: f32 = 8. + 10.;
const HEADING: f32 = 32. + 4.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Fork,
    Subagent,
    Transfer,
}

/// `ThreadRelationshipEdge`.
#[derive(Clone, Debug, PartialEq)]
struct Edge {
    source: String,
    target: String,
    kind: EdgeKind,
    status: Option<String>,
}

/// One row: a thread next to this one and how it relates.
#[derive(Clone, Debug, PartialEq)]
pub struct Relation {
    pub thread_id: String,
    pub kind: EdgeKind,
    /// `isParentThreadRelationship`: this thread came from that one.
    pub parent: bool,
    /// The current thread started this relation (`edge.sourceThreadId === currentThreadId`).
    pub outgoing: bool,
    pub side_chat: bool,
    pub status: Option<String>,
    pub title: String,
    created_ms: Option<i64>,
    /// A provider-native workflow's coordinator (`ThreadLineageWorkflowRow`).
    pub workflow: Option<super::lineage_workflow::WorkflowRelation>,
}

/// What the two sections show for one thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Relationships {
    pub related: Vec<Relation>,
    pub active: Vec<Relation>,
    pub previous: Vec<Relation>,
    pub side_chats: Vec<Relation>,
    pub running: usize,
    pub can_detach: bool,
    pub merge_target: Option<String>,
    pub merge_run: Option<String>,
    pub lineage_visible: bool,
    pub show_heading: bool,
    pub side_chats_visible: bool,
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn active_status(status: &str) -> bool {
    matches!(
        status,
        "pending" | "running" | "waiting" | "preparing" | "starting"
    )
}

/// `deriveThreadRelationshipGraph` from the shell, and the open thread's subagents and context
/// transfers when its detail is loaded.
fn edges(shell: &Shell, current: &str, detail: Option<&ThreadDetail>) -> Vec<Edge> {
    let mut edges: Vec<Edge> = Vec::new();
    let mut add = |edge: Edge| {
        let edge =
            if edge.kind == EdgeKind::Subagent && edge.status.as_deref() == Some("rolled_back") {
                Edge {
                    status: Some("interrupted".into()),
                    ..edge
                }
            } else {
                edge
            };
        match edges.iter().position(|e| {
            (e.source.as_str(), e.target.as_str(), e.kind)
                == (edge.source.as_str(), edge.target.as_str(), edge.kind)
        }) {
            Some(index) => edges[index] = edge,
            None => edges.push(edge),
        }
    };
    for thread in &shell.threads {
        let Some(parent) = thread.parent_thread_id() else {
            continue;
        };
        add(Edge {
            source: parent.to_owned(),
            target: thread.id.clone(),
            kind: if thread.lineage.relationship_to_parent.as_deref() == Some("subagent") {
                EdgeKind::Subagent
            } else {
                EdgeKind::Fork
            },
            status: thread
                .activity_run_status
                .clone()
                .or_else(|| Some(thread.status.clone())),
        });
    }
    if let Some(detail) = detail {
        for subagent in &detail.entities.subagents {
            let Some(child) = str_of(subagent, "childThreadId") else {
                continue;
            };
            let own = str_of(subagent, "status").map(str::to_owned);
            let thread = shell.thread(child);
            let status = thread
                .and_then(|t| t.activity_run_status.clone())
                .or_else(|| {
                    thread
                        .filter(|t| {
                            t.latest_run_id.is_some() && !own.as_deref().is_some_and(active_status)
                        })
                        .map(|t| t.status.clone())
                })
                .or(own);
            add(Edge {
                source: current.to_owned(),
                target: child.to_owned(),
                kind: EdgeKind::Subagent,
                status,
            });
        }
        for transfer in &detail.entities.context_transfers {
            let (Some(source), Some(target)) = (
                str_of(transfer, "sourceThreadId"),
                str_of(transfer, "targetThreadId"),
            ) else {
                continue;
            };
            if source == target {
                continue;
            }
            add(Edge {
                source: source.to_owned(),
                target: target.to_owned(),
                kind: EdgeKind::Transfer,
                status: str_of(transfer, "status").map(str::to_owned),
            });
        }
    }
    edges
}

/// `formatSubagentDisplayTitle`.
pub fn subagent_title(title: &str) -> String {
    let trimmed = title.trim_start();
    let display = if trimmed.len() >= 9 && trimmed[..9].eq_ignore_ascii_case("subagent:") {
        trimmed[9..].trim_start()
    } else {
        title
    };
    let Some(rest) = display.strip_prefix("/root/") else {
        return display.to_owned();
    };
    let name = rest.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let words: Vec<String> = name
        .split(|c: char| c == '_' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        })
        .collect();
    if words.is_empty() {
        display.to_owned()
    } else {
        words.join(" ")
    }
}

fn created_ms(value: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value?)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// `ThreadRelationshipsPanel`'s rows and groups for `current`.
pub fn resolve(
    shell: &Shell,
    current: &str,
    detail: Option<&ThreadDetail>,
    show_lineage: bool,
    show_side_chats: bool,
) -> Relationships {
    let edges = edges(shell, current, detail);
    let this = shell.thread(current);
    // `resolveMergeBackTargetThreadId`: only a fork merges back.
    let merge_target = this
        .filter(|t| t.lineage.relationship_to_parent.as_deref() == Some("fork"))
        .and_then(|t| t.parent_thread_id().map(str::to_owned));
    let subagent_titles: HashMap<&str, &str> = detail
        .map(|d| {
            d.entities
                .subagents
                .iter()
                .filter_map(|s| Some((str_of(s, "childThreadId")?, str_of(s, "title")?)))
                .collect()
        })
        .unwrap_or_default();
    let mut rows: Vec<Relation> = Vec::new();
    for edge in &edges {
        let related = if edge.source == current {
            &edge.target
        } else if edge.target == current {
            &edge.source
        } else {
            continue;
        };
        if rows.iter().any(|r| r.thread_id == *related) {
            continue;
        }
        let parent = edge.kind != EdgeKind::Transfer && edge.target == current;
        let thread = shell.thread(related);
        // A thread the shell no longer lists, unless a subagent names it, is gone.
        let fallback = subagent_titles.get(related.as_str()).copied();
        if thread.is_none() && (edge.kind != EdgeKind::Subagent || fallback.is_none()) {
            continue;
        }
        // `threadRelationshipRowStatus`.
        let status = if edge.kind == EdgeKind::Transfer || *related == edge.target {
            edge.status.clone()
        } else {
            thread.map(|t| {
                t.activity_run_status
                    .clone()
                    .unwrap_or_else(|| t.status.clone())
            })
        };
        let title = thread
            .map(|t| t.title.clone())
            .or_else(|| fallback.map(str::to_owned))
            .unwrap_or_else(|| related.clone());
        let subagent = edge.kind == EdgeKind::Subagent;
        // A coordinator subagent is its workflow: named by it, at its status.
        let workflow = (subagent && !parent)
            .then(|| super::lineage_workflow::relation(detail?, related, shell))
            .flatten();
        let status = workflow.as_ref().map(|w| Some(w.group.workflow.status.clone())).unwrap_or(status);
        let title = workflow
            .as_ref()
            .and_then(|w| w.group.workflow_name.clone())
            .unwrap_or(title);
        rows.push(Relation {
            thread_id: related.clone(),
            kind: edge.kind,
            parent,
            outgoing: edge.source == current,
            side_chat: !parent && thread.is_some_and(|t| t.lineage.side_chat == Some(true)),
            status,
            title: if subagent {
                subagent_title(&title)
            } else {
                title
            },
            created_ms: created_ms(thread.and_then(|t| t.created_at.as_deref())),
            workflow,
        });
    }
    // `orderWebThreadLineageRows`: the parent, then the merge target, then newest first.
    let rank = |r: &Relation| {
        if r.parent {
            0
        } else if Some(&r.thread_id) == merge_target.as_ref() {
            1
        } else {
            2
        }
    };
    rows.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| match (a.created_ms, b.created_ms) {
                (Some(x), Some(y)) if x != y => y.cmp(&x),
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (Some(_), None) => std::cmp::Ordering::Less,
                _ => a.thread_id.cmp(&b.thread_id),
            })
    });
    let mut out = Relationships {
        merge_target: merge_target.clone(),
        merge_run: detail
            .and_then(|d| d.latest_merge_back_run())
            .map(|r| r.id.clone())
            .filter(|_| merge_target.is_some()),
        can_detach: detail.is_some_and(ThreadDetail::can_detach),
        ..Default::default()
    };
    for row in rows {
        if row.side_chat {
            out.side_chats.push(row);
        } else if row.kind != EdgeKind::Subagent || row.parent {
            out.related.push(row);
        } else if row.status.as_deref().is_some_and(|s| {
            matches!(
                s,
                "completed" | "failed" | "error" | "cancelled" | "interrupted" | "idle"
            )
        }) {
            out.previous.push(row);
        } else {
            out.active.push(row);
        }
    }
    let unthreaded_running = detail.map_or(0, |d| {
        d.entities
            .subagents
            .iter()
            .filter(|s| s.get("childThreadId").is_none_or(Value::is_null))
            .filter(|s| str_of(s, "status") == Some("running"))
            .count()
    });
    out.running = unthreaded_running
        + out
            .active
            .iter()
            .filter(|r| r.status.as_deref() == Some("running"))
            .count();
    out.lineage_visible = show_lineage
        && (!out.related.is_empty()
            || !out.active.is_empty()
            || !out.previous.is_empty()
            || out.running > 0
            || (out.can_detach && !out.side_chats.is_empty()));
    out.show_heading =
        out.running > 0 || out.can_detach || !out.related.is_empty() || !out.active.is_empty();
    out.side_chats_visible = show_side_chats && !out.side_chats.is_empty();
    out
}

/// `threadRelationshipStatusLabel`.
pub fn status_label(status: Option<&str>) -> String {
    let label = match status {
        Some("preparing" | "starting") => "Starting",
        Some("running" | "in_progress") => "Running",
        Some("pending" | "queued") => "Queued",
        Some("waiting" | "blocked") => "Waiting",
        Some("completed") => "Done",
        Some("failed" | "error") => "Failed",
        Some("cancelled" | "interrupted") => "Stopped",
        Some("rolled_back") => "Reverted",
        Some("resolved_native") => "Resolved (native)",
        Some("resolved_portable") => "Resolved (portable)",
        Some("consumed") => "Consumed",
        Some("superseded") => "Superseded",
        Some("idle") => "Idle",
        _ => "Unknown",
    };
    t_ctx(label, "agent status")
}

/// What the rows' lists show past their first page, and whether "Previous agents" is open
/// (`ThreadLineageGroup`'s state), for the thread the card shows.
#[derive(Default, Clone)]
pub struct State {
    thread: Option<String>,
    visible: HashMap<&'static str, usize>,
    previous_open: bool,
    /// Workflow rows shown open, by thread.
    pub(super) workflows_open: std::collections::HashSet<String>,
    /// Phases opened or closed by hand, by workflow thread and phase.
    pub(super) phases_open: HashMap<(String, i64), bool>,
    /// The workflow a Stop is on its way for, by subagent.
    pub(super) stopping: Option<String>,
}

impl State {
    /// Starts over for another thread, as the web's groups remount with their key.
    pub fn follow(&mut self, thread: Option<&str>) {
        if self.thread.as_deref() != thread {
            *self = Self {
                thread: thread.map(str::to_owned),
                ..Default::default()
            };
        }
    }

    fn visible(&self, group: &'static str) -> usize {
        self.visible.get(group).copied().unwrap_or(INITIAL_COUNT)
    }
}

/// A list's height: its shown rows up to the cap, and "Show more" while some stay hidden.
fn list_height(rows: &[Relation], visible: usize, state: &State) -> f32 {
    let shown = rows.len().min(visible);
    let more = if rows.len() > shown { ROW } else { 0. };
    let body: f32 = rows
        .iter()
        .take(shown)
        .map(|r| super::lineage_workflow::row_height(r, state))
        .sum();
    body.min(LIST_MAX) + more
}

/// The sections' height in the card, past what density counts (the web measures these lists
/// out of `fittingHeight`). `after_content` is whether a section above them shows.
pub fn height(relationships: &Relationships, state: &State, after_content: bool) -> f32 {
    let mut total = 0.;
    let mut above = after_content;
    if relationships.lineage_visible {
        let mut body = 0.;
        for (group, rows) in [
            ("related", &relationships.related),
            ("active", &relationships.active),
        ] {
            if !rows.is_empty() {
                body += list_height(rows, state.visible(group), state);
            }
        }
        if !relationships.previous.is_empty() {
            body += ROW;
            if state.previous_open {
                body += list_height(&relationships.previous, state.visible("previous"), state);
            }
        }
        let heading = if relationships.show_heading {
            HEADING
        } else {
            0.
        };
        total += if above { 1. } else { 0. } + SECTION_PADDING + heading + body;
        above = true;
    }
    if relationships.side_chats_visible {
        let body = list_height(&relationships.side_chats, state.visible("side-chats"), state);
        total += if above { 1. } else { 0. } + SECTION_PADDING + HEADING + body;
    }
    total
}

/// `ThreadDetailsItems`' `lineage` and `sideChats` switches, on by default.
pub fn shown_items(stores: &Stores, cx: &App) -> (bool, bool) {
    use super::items::{Item, Settings};
    let visibility = Settings::read(&stores.prefs.read(cx).prefs).visibility();
    (visibility.shows(Item::Lineage), visibility.shows(Item::SideChats))
}

/// The relationships of the routed thread, with its detail when it is the loaded one.
pub fn for_route(stores: &Stores, cx: &App) -> Option<(String, Relationships)> {
    let Route::Thread(id) = stores.nav.read(cx).view().clone() else {
        return None;
    };
    let (lineage, side_chats) = shown_items(stores, cx);
    let shell = &stores.shell.read(cx).shell;
    let store = stores.thread.read(cx);
    let detail = (store.thread_id.as_deref() == Some(id.as_str())).then(|| store.detail.as_ref());
    let relationships = resolve(shell, &id, detail, lineage, side_chats);
    Some((id, relationships))
}

/// A two-line tooltip: the full title, which the row truncates, and what a click does
/// (`LineageTooltipContent`).
pub(super) fn tooltip(title: String, hint: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        let (title, hint) = (title.clone(), hint.clone());
        Tooltip::element(move |_, cx| {
            v_flex()
                .child(div().font_weight(FontWeight::MEDIUM).child(title.clone()))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(hint.clone()),
                )
        })
        .build(window, cx)
    }
}

/// `relationshipHint`.
fn hint(relation: &Relation) -> String {
    if relation.side_chat {
        return t("Open side chat");
    }
    match relation.kind {
        EdgeKind::Transfer => t("Open context transfer in this chat"),
        EdgeKind::Subagent if relation.outgoing => t("Open subagent"),
        EdgeKind::Subagent => t("Open parent agent in this chat"),
        EdgeKind::Fork if relation.outgoing => t("Open fork in this chat"),
        EdgeKind::Fork => t("Open parent thread in this chat"),
    }
}

/// `ThreadRelationshipIcon`: the 16px glyph and its status dot at the bottom right.
pub(super) fn relation_icon(glyph: Icon, status: Option<&str>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let color: Hsla = match status {
        Some("running" | "in_progress" | "pending" | "waiting") => INFO.into(),
        Some("failed" | "error") => theme.danger,
        Some("completed") => SUCCESS.into(),
        _ => theme.muted_foreground.opacity(0.45),
    };
    // `border-card`: the card's flattened glass, so the dot cuts into the glyph.
    let card = crate::ui::popup::glass(cx);
    div()
        .relative()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(glyph.size(px(16.)).text_color(theme.muted_foreground))
        .child(
            div()
                .absolute()
                .right(px(-4.))
                .bottom(px(-4.))
                .size(px(8.))
                .rounded_full()
                .border_2()
                .border_color(card)
                .bg(card.blend(color)),
        )
        .into_any_element()
}

/// Where a click on a row goes. A side chat or subagent of this thread opens beside it or in
/// its place as the click and `sideThreadOpenTarget` ask (`openSideThread`); anything else
/// opens in place, and a side chat elsewhere as a tab of its own parent
/// (`resolveThreadOpenRoute`).
pub(super) fn open(stores: &Stores, current: &str, relation: &Relation, alternate: bool, cx: &mut App) {
    let side_thread =
        relation.side_chat || (relation.kind == EdgeKind::Subagent && !relation.parent);
    if side_thread {
        let preference =
            crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "sideThreadOpenTarget");
        let panel = (preference.as_str() != Some("main")) != alternate;
        if panel {
            crate::ui::right_panel::side_chat::open_tab(stores, current, &relation.thread_id, cx);
        } else {
            stores.navigate(Route::Thread(relation.thread_id.clone()), cx);
        }
        return;
    }
    let shell = &stores.shell.read(cx).shell;
    let parent = shell
        .thread(&relation.thread_id)
        .and_then(|t| t.side_chat_parent().map(str::to_owned));
    match parent {
        Some(parent) => {
            crate::ui::right_panel::side_chat::open_tab(stores, &parent, &relation.thread_id, cx);
            if parent != current {
                stores.navigate(Route::Thread(parent), cx);
            }
        }
        None if relation.thread_id != current => {
            stores.navigate(Route::Thread(relation.thread_id.clone()), cx)
        }
        None => {}
    }
}

/// `thread.merge_back` from this fork's latest finished run, then its target opens.
fn merge_back(stores: &Stores, source: &str, target: &str, run: &str, cx: &mut App) {
    let command = json!({
        "type": "thread.merge_back",
        "commandId": crate::client::new_id(),
        "createdBy": "user",
        "creationSource": "web",
        "sourceThreadId": source,
        "targetThreadId": target,
        "sourcePoint": {"type": "run", "runId": run},
    });
    let reply = stores
        .client
        .call_with_reply("orchestration.dispatchCommand", command);
    let (stores, target) = (stores.clone(), target.to_owned());
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| match result {
            Ok(Ok(_)) => stores.navigate(Route::Thread(target), cx),
            _ => stores.toast(ToastKind::Error, t("Could not merge back"), None, Some(5), cx),
        });
    })
    .detach();
}

/// `stopThreadSession`: detaches every provider session the thread holds.
fn detach(stores: &Stores, thread_id: &str, cx: &mut App) {
    let sessions: Vec<String> = stores
        .thread
        .read(cx)
        .detail
        .entities
        .provider_sessions
        .iter()
        .filter_map(|s| str_of(s, "id").map(str::to_owned))
        .collect();
    let command_id = crate::client::new_id();
    let replies: Vec<_> = sessions
        .iter()
        .map(|session| {
            stores.client.call_with_reply(
                "orchestration.dispatchCommand",
                json!({
                    "type": "provider-session.detach",
                    "commandId": format!("{command_id}:detach:{session}"),
                    "threadId": thread_id,
                    "providerSessionId": session,
                    "reason": "client-requested",
                }),
            )
        })
        .collect();
    let stores = stores.clone();
    cx.spawn(async move |cx| {
        for reply in replies {
            if !matches!(reply.recv().await, Ok(Ok(_))) {
                cx.update(|cx| {
                    stores.toast(
                        ToastKind::Error,
                        t("Could not disconnect agent session"),
                        None,
                        Some(5),
                        cx,
                    )
                });
                return;
            }
        }
    })
    .detach();
}

/// The "…" trigger, which holds its fill while the menu is open.
#[derive(IntoElement)]
struct More {
    element: Stateful<Div>,
    open: bool,
}

impl Selectable for More {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for More {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let fill = fill(cx);
        self.element.when(self.open, |e| e.bg(fill))
    }
}

/// Renders the sections into `sections`, each with the rule it takes from what precedes it.
pub struct Sections<'a> {
    pub stores: &'a Stores,
    pub current: &'a str,
    pub relationships: &'a Relationships,
    pub state: &'a State,
}

impl Sections<'_> {
    fn row(&self, relation: &Relation, update: &Update, cx: &App) -> AnyElement {
        if let Some(workflow) = &relation.workflow {
            return self.workflow_row(relation, workflow, update, cx);
        }
        let theme = cx.theme();
        let fill = fill(cx);
        let glyph = if relation.parent {
            lucide(Lucide::CornerLeftUp)
        } else if relation.kind == EdgeKind::Subagent {
            lucide(Lucide::Bot)
        } else if relation.side_chat {
            lucide(Lucide::MessagesSquare)
        } else {
            lucide(Lucide::GitFork)
        };
        let merge_target = self.relationships.merge_target.as_deref() == Some(&relation.thread_id);
        let status = status_label(relation.status.as_deref());
        let failed = matches!(relation.status.as_deref(), Some("failed" | "error"));
        let status_color = if failed {
            theme.danger
        } else {
            theme.muted_foreground
        };
        let group = SharedString::from(format!("lineage-row-{}", relation.thread_id));
        let title = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .tw(14., 16.)
            .text_color(theme.foreground.opacity(0.85))
            .child(relation.title.clone());
        let arrow = div()
            .flex_none()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .child(
                lucide(Lucide::ArrowRight)
                    .size(px(12.))
                    .text_color(theme.muted_foreground),
            );
        let content = h_flex()
            .id(SharedString::from(format!(
                "lineage-open-{}",
                relation.thread_id
            )))
            .h(px(ROW))
            .min_w_0()
            .px(px(11.))
            .gap(px(10.))
            .rounded(px(8.))
            .tw(13., 19.5)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground.opacity(0.8))
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .tooltip(tooltip(relation.title.clone(), hint(relation).into()))
            .child(relation_icon(glyph, relation.status.as_deref(), cx))
            .child(title)
            .child(arrow)
            .when(!merge_target, |r| {
                r.child(
                    div()
                        .flex_none()
                        .tw_2xs()
                        .text_color(status_color)
                        .child(status.clone()),
                )
            });
        let open_relation = |content: Stateful<Div>| {
            let (stores, current, relation) = (
                self.stores.clone(),
                self.current.to_owned(),
                relation.clone(),
            );
            let (aux_stores, aux_current, aux_relation) = (
                self.stores.clone(),
                self.current.to_owned(),
                relation.clone(),
            );
            content
                .on_click(move |event, _, cx| {
                    let m = event.modifiers();
                    let alternate = if cfg!(target_os = "macos") {
                        m.platform
                    } else {
                        m.control
                    };
                    open(&stores, &current, &relation, alternate, cx)
                })
                .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
                    open(&aux_stores, &aux_current, &aux_relation, true, cx)
                })
        };
        if !merge_target {
            return div()
                .group(group)
                .w_full()
                .child(open_relation(content.w_full()))
                .into_any_element();
        }
        // `THREAD_DETAILS_PANEL_SPLIT_GROUP_CLASS`: open the parent, or merge this fork back.
        let rule = theme.border.opacity(0.65);
        let parent_title = relation.title.clone();
        let run = self.relationships.merge_run.clone();
        let can_merge = run.is_some();
        let merge_tip = if !can_merge {
            t("Complete a run in this fork before merging it back")
        } else {
            t_with("Merge this conversation back into {parentTitle}", &[("parentTitle", &parent_title)])
        };
        let (stores, source, target) = (
            self.stores.clone(),
            self.current.to_owned(),
            relation.thread_id.clone(),
        );
        let page = crate::ui::popup::glass(cx);
        let merge = div()
            .id("lineage-merge-back")
            .size(px(ROW))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .tooltip(crate::ui::widgets::tip(merge_tip))
            .child(
                lucide(Lucide::GitMerge)
                    .size(px(12.))
                    .text_color(if can_merge {
                        theme.foreground.opacity(0.8)
                    } else {
                        page.blend(theme.foreground.opacity(0.8 * 0.64))
                    }),
            )
            .map(|b| {
                if let Some(run) = run {
                    b.cursor_pointer()
                        .hover(move |s| s.bg(fill))
                        .on_click(move |_, _, cx| merge_back(&stores, &source, &target, &run, cx))
                } else {
                    b.cursor(CursorStyle::OperationNotAllowed)
                }
            });
        h_flex()
            .id(SharedString::from(format!(
                "lineage-split-{}",
                relation.thread_id
            )))
            .group(group.clone())
            .w_full()
            .h(px(ROW))
            .rounded(px(8.))
            .hover(move |s| s.bg(fill))
            .child(open_relation(content.flex_1()))
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .flex_none()
                    .group_hover(group, move |s| s.bg(rule)),
            )
            .child(merge)
            .child(
                div()
                    .flex_none()
                    .pl_1()
                    .pr(px(10.))
                    .tw_2xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(status),
            )
            .into_any_element()
    }

    /// `ThreadLineageRowList`: up to the cap, then it scrolls; "Show N more" pages the rest.
    fn list(
        &self,
        group: &'static str,
        rows: &[Relation],
        on_more: impl Fn(&'static str, &mut App) + 'static,
        update: &Update,
        cx: &App,
    ) -> AnyElement {
        let visible = self.state.visible(group);
        let hidden = rows.len().saturating_sub(visible);
        let shown: Vec<AnyElement> = rows.iter().take(visible).map(|r| self.row(r, update, cx)).collect();
        let height: f32 = rows
            .iter()
            .take(visible)
            .map(|r| super::lineage_workflow::row_height(r, self.state))
            .sum();
        let fill = fill(cx);
        let theme = cx.theme();
        let hover = theme.foreground.opacity(0.8);
        let height = height.min(LIST_MAX);
        v_flex()
            .child(
                div()
                    .id(SharedString::from(format!("lineage-list-{group}")))
                    .h(px(height))
                    .overflow_y_scroll()
                    .children(shown),
            )
            .when(hidden > 0, |list| {
                list.child(
                    h_flex()
                        .id(SharedString::from(format!("lineage-more-{group}")))
                        .h(px(ROW))
                        .w_full()
                        .px(px(10.))
                        .gap(px(10.))
                        .rounded(px(8.))
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .cursor_pointer()
                        .hover(move |s| s.bg(fill).text_color(hover))
                        .child(lucide(Lucide::Plus).size(px(16.)).flex_none())
                        .child(crate::i18n::t_text(
                            "Show {1} more",
                            &[&crate::i18n::number(hidden.min(PAGE_COUNT))],
                            None,
                        ))
                        .on_click(move |_, _, cx| on_more(group, cx)),
                )
            })
            .into_any_element()
    }

    /// `ThreadDetailsSection`: `px-2 pt-2 pb-2.5`, a rule after a section above, and the
    /// `text-2xs` heading with its actions.
    fn section(
        &self,
        title: String,
        heading: bool,
        actions: Option<AnyElement>,
        body: Vec<AnyElement>,
        ruled: bool,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        v_flex()
            .px_2()
            .pt_2()
            .pb(px(10.))
            .when(ruled, |s| {
                s.border_t_1().border_color(theme.border.opacity(0.65))
            })
            .when(heading, |s| {
                s.child(
                    h_flex()
                        .mb_1()
                        .min_h(px(32.))
                        .min_w_0()
                        .px(px(10.))
                        .gap_2()
                        .justify_between()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .tw_2xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.muted_foreground)
                                .child(title),
                        )
                        .children(actions),
                )
            })
            .children(body)
            .into_any_element()
    }

    /// The Lineage section, then Side chats; `ruled` is whether a section above shows.
    pub fn render(
        &self,
        ruled: bool,
        update: impl Fn(&mut App, &dyn Fn(&mut State)) + Clone + 'static,
        cx: &App,
    ) -> Vec<AnyElement> {
        let r = self.relationships;
        let mut out = Vec::new();
        let shared: Update = std::rc::Rc::new(update.clone());
        let more = {
            let update = update.clone();
            move |group: &'static str, cx: &mut App| {
                update(cx, &|state: &mut State| {
                    let visible = state.visible(group) + PAGE_COUNT;
                    state.visible.insert(group, visible);
                })
            }
        };
        let mut above = ruled;
        if r.lineage_visible {
            let mut body = Vec::new();
            for (group, rows) in [("related", &r.related), ("active", &r.active)] {
                if !rows.is_empty() {
                    body.push(self.list(group, rows, more.clone(), &shared, cx));
                }
            }
            if !r.previous.is_empty() {
                body.push(self.previous_header(update.clone(), cx));
                if self.state.previous_open {
                    body.push(self.list("previous", &r.previous, more.clone(), &shared, cx));
                }
            }
            let title = if r.running > 0 {
                t_with("Lineage · {runningCount} running", &[("runningCount", &crate::i18n::number(r.running))])
            } else {
                t_ctx("Lineage", "thread details section: parent and child agents")
            };
            let actions = r.can_detach.then(|| self.more_menu(cx));
            out.push(self.section(title, r.show_heading, actions, body, above, cx));
            above = true;
        }
        if r.side_chats_visible {
            let running = r
                .side_chats
                .iter()
                .filter(|s| s.status.as_deref() == Some("running"))
                .count();
            let title = if running > 0 {
                t_with("Side chats · {runningSideChats} running", &[("runningSideChats", &crate::i18n::number(running))])
            } else {
                t("Side chats")
            };
            let body = vec![self.list("side-chats", &r.side_chats, more, &shared, cx)];
            out.push(self.section(title, true, None, body, above, cx));
        }
        out
    }

    /// "Previous agents": a collapsed group with its count, opened by its header.
    fn previous_header(
        &self,
        update: impl Fn(&mut App, &dyn Fn(&mut State)) + 'static,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let fill = fill(cx);
        let open = self.state.previous_open;
        let failed = self
            .relationships
            .previous
            .iter()
            .filter(|r| matches!(r.status.as_deref(), Some("failed" | "error")))
            .count();
        h_flex()
            .id("lineage-previous")
            .h(px(ROW))
            .w_full()
            .px(px(11.))
            .gap(px(10.))
            .rounded(px(8.))
            .tw(13., 19.5)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground.opacity(0.8))
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .child(icon(Lucide::Bot, 16., cx))
            .child(div().flex_1().min_w_0().truncate().child(t("Previous agents")))
            .when(failed > 0, |h| {
                h.child(
                    div()
                        .flex_none()
                        .text_size(px(10.))
                        .line_height(px(10.))
                        .text_color(crate::theme::extra(cx).error_foreground)
                        .child(crate::i18n::t_text("{1} failed", &[&crate::i18n::number(failed)], None)),
                )
            })
            .when(!open, |h| {
                h.child(
                    div()
                        .flex_none()
                        .tw_xs()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme.muted_foreground)
                        .child(self.relationships.previous.len().to_string()),
                )
            })
            .child(icon(
                if open {
                    Lucide::ChevronDown
                } else {
                    Lucide::ChevronRight
                },
                16.,
                cx,
            ))
            .on_click(move |_, _, cx| {
                update(cx, &|state: &mut State| {
                    state.previous_open = !state.previous_open
                })
            })
            .into_any_element()
    }

    /// The heading's "More thread actions" menu: "Disconnect agent session".
    fn more_menu(&self, cx: &App) -> AnyElement {
        let fill = fill(cx);
        let (stores, thread) = (self.stores.clone(), self.current.to_owned());
        // `min-w-60`.
        let menu_width = 240.;
        Popover::new("lineage-more-menu")
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(More {
                element: div()
                    .id("lineage-more")
                    .size(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(fill))
                    .tooltip(crate::ui::widgets::tip(t("More thread actions")))
                    .child(icon(Lucide::Ellipsis, 14., cx)),
                open: false,
            })
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let (stores, thread) = (stores.clone(), thread.clone());
                crate::ui::popup::menu(cx).min_w(px(menu_width)).child(
                    crate::ui::popup::item("lineage-disconnect", cx)
                        .child(
                            Icon::empty()
                                .path("icons/unplug.svg")
                                .size(px(14.))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(crate::i18n::t_jsx("Disconnect agent session"))
                        .on_click(move |_, window, cx| {
                            detach(&stores, &thread, cx);
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                        }),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Relation, State, height, resolve, status_label, subagent_title};
    use crate::model::Shell;
    use serde_json::{Value, json};

    fn shell(threads: Vec<Value>) -> Shell {
        let mut shell = Shell::default();
        shell.apply(&json!({"kind": "snapshot", "snapshot": {"projects": [], "threads": threads}}));
        shell
    }

    fn thread(id: &str, extra: Value) -> Value {
        let mut base = json!({"id": id, "projectId": "p", "title": id, "status": "idle", "createdAt": "2026-01-01T00:00:00Z"});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    #[test]
    fn side_chats_and_forks_group_apart() {
        let fork_of =
            |parent: &str| json!({"parentThreadId": parent, "relationshipToParent": "fork"});
        let main = json!({"lineage": fork_of("root"), "forkedFrom": {"type": "run", "threadId": "root", "runId": "r"}});
        let mut side_lineage = fork_of("main");
        side_lineage["sideChat"] = json!(true);
        let side = json!({"status": "running", "lineage": side_lineage});
        let fork = json!({"createdAt": "2026-01-02T00:00:00Z", "lineage": fork_of("main")});
        let agent_lineage = json!({"parentThreadId": "main", "relationshipToParent": "subagent"});
        let agent = json!({"status": "completed", "lineage": agent_lineage});
        let shell = shell(vec![
            thread("main", main),
            thread("root", json!({})),
            thread("side", side),
            thread("fork", fork),
            thread("agent", agent),
        ]);
        let r = resolve(&shell, "main", None, true, true);
        let ids = |rows: &[Relation]| rows.iter().map(|r| r.thread_id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&r.related), ["root", "fork"]);
        assert!(r.related[0].parent);
        assert_eq!(r.merge_target.as_deref(), Some("root"));
        assert_eq!(ids(&r.side_chats), ["side"]);
        assert_eq!(status_label(r.side_chats[0].status.as_deref()), "Running");
        assert_eq!(ids(&r.previous), ["agent"]);
        assert!(r.lineage_visible && r.show_heading && r.side_chats_visible);
        // The section heights: heading, rows, padding, and a rule above each.
        let state = State::default();
        assert_eq!(
            height(&r, &state, true),
            (1. + 18. + 36. + 64. + 32.) + (1. + 18. + 36. + 32.)
        );
    }

    #[test]
    fn a_thread_with_only_side_chats_shows_just_that_section() {
        let side = json!({"lineage": {"parentThreadId": "main", "sideChat": true}});
        let shell = shell(vec![thread("main", json!({})), thread("side", side)]);
        let r = resolve(&shell, "main", None, true, true);
        assert!(!r.lineage_visible);
        assert!(r.side_chats_visible);
        assert_eq!(status_label(r.side_chats[0].status.as_deref()), "Idle");
        assert_eq!(height(&r, &State::default(), true), 87.);
        assert_eq!(
            subagent_title("Subagent: /root/code_review/"),
            "Code Review"
        );
    }
}
