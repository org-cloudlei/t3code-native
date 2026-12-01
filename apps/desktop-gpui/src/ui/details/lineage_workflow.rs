//! `ThreadLineageWorkflowRow.tsx`: a provider-native workflow's coordinator in the Lineage
//! section. Its row opens the workflow's thread; the chevron beside it lists the agents by
//! phase, and while the workflow runs, Stop ends all of it.

use crate::i18n::{t, t_ctx_with, t_with};
use crate::i18n::{t_jsx, t_jsx_ctx};
use super::lineage::{Relation, Sections, State, Update, open, relation_icon, tooltip};
use super::{ROW, fill};
use crate::model::Shell;
use crate::model::activity;
use crate::model::subagent_workflow::{self as workflow, Group, Member, PhaseState};
use crate::model::thread::ThreadDetail;
use crate::model::timeline::now_ms;
use crate::state::Stores;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// `CollapsibleSectionHeader`'s `h-8`.
const PHASE_HEADER: f32 = 32.;
/// "No agents yet": `py-1.5` around a `text-2xs` line.
const EMPTY: f32 = 12. + 16.;
/// The open list's `ps-6.5`.
const INDENT: f32 = 26.;

/// The coordinator behind a subagent row, when it runs a workflow.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkflowRelation {
    pub group: Group,
    pub subagent_id: String,
    /// `canStopWorkflow`: a running Claude workflow stops as a whole.
    pub can_stop: bool,
    pub driver: String,
}

/// The workflow a subagent row stands for, from the open thread's subagent records.
pub fn relation(detail: &ThreadDetail, child: &str, _shell: &Shell) -> Option<WorkflowRelation> {
    let record = detail
        .entities
        .subagents
        .iter()
        .find(|s| s.get("childThreadId").and_then(Value::as_str) == Some(child))?;
    let group = workflow::group(record)?;
    let field = |key: &str| record.get(key).and_then(Value::as_str);
    let driver = field("driver").unwrap_or("").to_owned();
    Some(WorkflowRelation {
        can_stop: group.workflow.status == "running"
            && field("origin") == Some("provider_native")
            && driver == "claudeAgent",
        subagent_id: group.workflow.id.clone(),
        driver,
        group,
    })
}

fn phase_open(state: &State, thread: &str, phase: &workflow::Phase) -> bool {
    state
        .phases_open
        .get(&(thread.to_owned(), phase.index))
        .copied()
        .unwrap_or(phase.state == PhaseState::Running)
}

/// A row's height in the list: one row, and an open workflow's phases and agents.
pub fn row_height(relation: &Relation, state: &State) -> f32 {
    let Some(workflow) = &relation.workflow else {
        return ROW;
    };
    if !state.workflows_open.contains(&relation.thread_id) {
        return ROW;
    }
    let group = &workflow.group;
    let phases: Vec<_> = group.phases.iter().filter(|p| !p.members.is_empty()).collect();
    let mut height = ROW;
    for phase in &phases {
        height += PHASE_HEADER;
        if phase_open(state, &relation.thread_id, phase) {
            height += phase.members.len() as f32 * ROW;
        }
    }
    height += group.unphased.len() as f32 * ROW;
    if phases.is_empty() && group.unphased.is_empty() {
        height += EMPTY;
    }
    height
}

/// `formatCompactElapsedSeconds`, which the collapsed row shows.
fn compact_elapsed(ms: i64) -> String {
    let n = crate::i18n::number;
    let seconds = (ms / 1000).max(0);
    if seconds < 60 {
        return t_ctx_with("{seconds}s", "elapsed time, seconds", &[("seconds", &n(seconds))]);
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return t_ctx_with("{minutes}m", "elapsed time, minutes", &[("minutes", &n(minutes))]);
    }
    if minutes >= 600 {
        return t_ctx_with("{hours}h", "elapsed time, hours", &[("hours", &n(minutes / 60))]);
    }
    let tenths = (minutes / 6) as f64 / 10.;
    t_ctx_with("{hours}h", "elapsed time, hours", &[("hours", &crate::i18n::number(tenths))])
}

fn member_elapsed(status: &str, started: Option<i64>, completed: Option<i64>) -> Option<i64> {
    activity::elapsed_ms(status, started, completed, now_ms())
}

/// `phaseElapsed`: from its first start to its last end once nothing in it runs.
fn phase_elapsed(phase: &workflow::Phase) -> Option<String> {
    let running = phase.state == PhaseState::Running;
    let started = phase.members.iter().filter_map(|m| m.started_ms).min()?;
    let completed = if running {
        None
    } else {
        Some(phase.members.iter().filter_map(|m| m.completed_ms).max()?)
    };
    let status = if running { "running" } else { "completed" };
    member_elapsed(status, Some(started), completed).map(activity::format_elapsed_seconds)
}

/// `phaseStatusLabel`.
fn phase_failed(phase: &workflow::Phase) -> bool {
    phase.state != PhaseState::Running && phase.members.iter().any(|m| m.status == "failed")
}

fn stop_workflow(stores: &Stores, thread: &str, subagent: &str, update: Update, cx: &mut App) {
    let id = subagent.to_owned();
    update(cx, &|state: &mut State| state.stopping = Some(id.clone()));
    let reply = stores.client.call_with_reply(
        "orchestration.stopWorkflow",
        json!({"threadId": thread, "subagentId": subagent}),
    );
    let stores = stores.clone();
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| {
            update(cx, &|state: &mut State| state.stopping = None);
            if !matches!(result, Ok(Ok(_))) {
                stores.notify_error(t("Could not stop workflow"), cx);
            }
        });
    })
    .detach();
}

impl Sections<'_> {
    /// `ThreadLineageWorkflowRow`.
    pub(super) fn workflow_row(
        &self,
        relation: &Relation,
        workflow: &WorkflowRelation,
        update: &Update,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let fill = fill(cx);
        let thread = relation.thread_id.clone();
        let expanded = self.state.workflows_open.contains(&thread);
        let group = &workflow.group;
        let coordinator = &group.workflow;
        let stopping = self.state.stopping.as_deref() == Some(workflow.subagent_id.as_str());
        let stop_disabled = self.state.stopping.is_some();
        let failed = matches!(relation.status.as_deref(), Some("failed" | "error"));
        let elapsed = member_elapsed(&coordinator.status, coordinator.started_ms, coordinator.completed_ms);
        let hover_key = SharedString::from(format!("lineage-workflow-{thread}"));
        let title = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .tw(14., 16.)
            .text_color(theme.foreground.opacity(0.85))
            .child(relation.title.clone());
        // The elapsed time makes way for Stop while the row is hovered.
        let trailing = (!failed && (elapsed.is_some() || workflow.can_stop)).then(|| {
            div()
                .flex_none()
                .tw_2xs()
                .font_weight(FontWeight::NORMAL)
                .text_color(theme.muted_foreground)
                .when(workflow.can_stop, |d| {
                    d.min_w(px(24.))
                        .flex()
                        .justify_end()
                        .group_hover(hover_key.clone(), |s| s.invisible())
                })
                .child(elapsed.map(compact_elapsed).unwrap_or_default())
        });
        let content = {
            let (stores, current, relation) = (self.stores.clone(), self.current.to_owned(), relation.clone());
            h_flex()
                .id(SharedString::from(format!("lineage-open-{thread}")))
                .flex_1()
                .h(px(ROW))
                .min_w_0()
                .px(px(11.))
                .gap(px(10.))
                .rounded_l(px(8.))
                .tw(13., 19.5)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground.opacity(0.8))
                .cursor_pointer()
                .hover(move |s| s.bg(fill))
                .tooltip(tooltip(relation.title.clone(), t("Open subagent").into()))
                .child(relation_icon(lucide(Lucide::Bot), relation.status.as_deref(), cx))
                .child(title)
                .children(trailing)
                .on_click(move |event, _, cx| {
                    let m = event.modifiers();
                    let alternate = if cfg!(target_os = "macos") { m.platform } else { m.control };
                    open(&stores, &current, &relation, alternate, cx)
                })
        };
        let rule = theme.border.opacity(0.65);
        let toggle = {
            let update = update.clone();
            let thread = thread.clone();
            div()
                .id(SharedString::from(format!("lineage-workflow-toggle-{thread}")))
                .size(px(ROW))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_r(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(fill))
                .child(
                    lucide(if expanded { Lucide::ChevronUp } else { Lucide::ChevronDown })
                        .size(px(14.))
                        .text_color(theme.muted_foreground),
                )
                .on_click(move |_, _, cx| {
                    let thread = thread.clone();
                    update(cx, &move |state: &mut State| {
                        if !state.workflows_open.remove(&thread) {
                            state.workflows_open.insert(thread.clone());
                        }
                    })
                })
        };
        let stop = workflow.can_stop.then(|| {
            let (stores, current, subagent, update) = (
                self.stores.clone(),
                self.current.to_owned(),
                workflow.subagent_id.clone(),
                update.clone(),
            );
            let danger = theme.danger;
            let mark = theme.muted_foreground;
            let stop_key = SharedString::from(format!("lineage-workflow-stop-{thread}"));
            div()
                .absolute()
                .right(px(36.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .invisible()
                .group_hover(hover_key.clone(), |s| s.visible())
                .child(
                    div()
                        .id(stop_key.clone())
                        .group(stop_key.clone())
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .text_color(theme.muted_foreground)
                        .when(!stop_disabled, |b| {
                            b.cursor_pointer()
                                .hover(move |s| s.bg(fill).text_color(danger))
                                .on_click(move |_, _, cx| {
                                    stop_workflow(&stores, &current, &subagent, update.clone(), cx)
                                })
                        })
                        .when(stop_disabled, |b| b.opacity(0.64))
                        .tooltip(crate::ui::widgets::tip(t_jsx("Stop entire workflow")))
                        .child(if stopping {
                            lucide(Lucide::LoaderCircle).size(px(12.)).into_any_element()
                        } else {
                            // `SquareIcon fill-current`, which turns destructive with the button.
                            div()
                                .size(px(9.))
                                .rounded(px(2.))
                                .bg(mark)
                                .when(!stop_disabled, |d| d.group_hover(stop_key.clone(), move |s| s.bg(danger)))
                                .into_any_element()
                        }),
                )
        });
        let header = h_flex()
            .id(SharedString::from(format!("lineage-split-{thread}")))
            .group(hover_key.clone())
            .relative()
            .w_full()
            .h(px(ROW))
            .rounded(px(8.))
            .hover(move |s| s.bg(fill))
            .child(content)
            .children(stop)
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .flex_none()
                    .group_hover(hover_key, move |s| s.bg(rule)),
            )
            .child(toggle);
        let body = expanded.then(|| self.workflow_members(relation, workflow, update, cx));
        v_flex().w_full().child(header).children(body).into_any_element()
    }

    /// The open workflow: each phase under its header, then the agents outside any phase.
    fn workflow_members(
        &self,
        relation: &Relation,
        workflow: &WorkflowRelation,
        update: &Update,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let fill = fill(cx);
        let thread = &relation.thread_id;
        let group = &workflow.group;
        let phases: Vec<_> = group.phases.iter().filter(|p| !p.members.is_empty()).collect();
        let mut list = v_flex().pl(px(INDENT));
        for phase in &phases {
            let open = phase_open(self.state, thread, phase);
            let emphasized = phase.state == PhaseState::Running;
            // `text-sidebar-foreground/80` running, else `text-sidebar-muted-foreground`.
            let label = if emphasized {
                theme.sidebar_foreground.opacity(0.8)
            } else {
                theme.muted_foreground
            };
            let count = t_with(
                "{count, plural, one {{settled}/{count} agent} other {{settled}/{count} agents}}",
                &[
                    ("count", &crate::i18n::number(phase.members.len())),
                    ("settled", &crate::i18n::number(phase.settled)),
                ],
            );
            let key = (thread.clone(), phase.index);
            let update = update.clone();
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("lineage-phase-{thread}-{}", phase.index)))
                    .h(px(PHASE_HEADER))
                    .w_full()
                    .pl_2()
                    .pr(px(10.))
                    .gap_2()
                    .rounded(px(6.))
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(label)
                    .cursor_pointer()
                    .child(div().min_w_0().truncate().child(phase.title.clone()))
                    // The rule gives way to the trailing count, so it does not read as a leader.
                    .child(div().h(px(1.)).min_w_2().flex_1())
                    .when(phase_failed(phase), |h| {
                        h.child(
                            div()
                                .flex_none()
                                .text_size(px(10.))
                                .line_height(px(10.))
                                .text_color(crate::theme::extra(cx).error_foreground)
                                .child(t_jsx_ctx("Failed", "workflow phase status")),
                        )
                    })
                    .child(div().flex_none().tw_2xs().font_weight(FontWeight::NORMAL).child(count))
                    .children(phase_elapsed(phase).map(|elapsed| {
                        div().flex_none().tw_2xs().font_weight(FontWeight::NORMAL).child(elapsed)
                    }))
                    .child(
                        lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight })
                            .size(px(12.))
                            .flex_none(),
                    )
                    .on_click(move |_, _, cx| {
                        let key = key.clone();
                        update(cx, &move |state: &mut State| {
                            state.phases_open.insert(key.clone(), !open);
                        })
                    }),
            );
            if open {
                for member in &phase.members {
                    list = list.child(self.workflow_member(member, fill, cx));
                }
            }
        }
        for member in &group.unphased {
            list = list.child(self.workflow_member(member, fill, cx));
        }
        if phases.is_empty() && group.unphased.is_empty() {
            list = list.child(
                div()
                    .px(px(10.))
                    .py_1p5()
                    .tw_2xs()
                    .text_color(theme.muted_foreground.opacity(0.7))
                    .child(t_jsx("No agents yet")),
            );
        }
        list.into_any_element()
    }

    /// `WorkflowMemberRow`: the agent, how long it ran, and its chat when it has one.
    fn workflow_member(&self, member: &Member, fill: Hsla, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let elapsed = member
            .started_ms
            .and_then(|_| member_elapsed(&member.status, member.started_ms, member.completed_ms))
            .map(activity::format_elapsed_seconds);
        let row = h_flex()
            .id(SharedString::from(format!("lineage-member-{}", member.id)))
            .h(px(ROW))
            .w_full()
            .min_w_0()
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(8.))
            .tw(13., 19.5)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground.opacity(0.8))
            .child(relation_icon(lucide(Lucide::Bot), Some(&member.status), cx))
            .child(div().flex_1().min_w_0().truncate().child(member.title.clone()))
            .children(elapsed.map(|elapsed| {
                div()
                    .flex_none()
                    .tw_2xs()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.muted_foreground)
                    .child(elapsed)
            }));
        match member.child_thread_id.clone() {
            Some(child) => {
                let (stores, current) = (self.stores.clone(), self.current.to_owned());
                row.cursor_pointer()
                    .hover(move |s| s.bg(fill))
                    .on_click(move |event, _, cx| {
                        let alternate = event.modifiers().secondary(cx);
                        crate::ui::timeline::open_thread(&stores, &current, &child, alternate, cx)
                    })
                    .into_any_element()
            }
            // `disabled`: 64% opaque.
            None => row.opacity(0.64).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{compact_elapsed, row_height};
    use crate::model::Shell;
    use crate::model::thread::ThreadDetail;
    use crate::ui::details::lineage::{State, resolve};
    use serde_json::json;

    #[test]
    fn a_coordinator_row_is_its_workflow_and_opens_to_its_phases() {
        let mut shell = Shell::default();
        shell.apply(&json!({"kind": "snapshot", "snapshot": {"projects": [], "threads": [
            {"id": "main", "projectId": "p", "title": "Main", "status": "running"},
            {"id": "child", "projectId": "p", "title": "Subagent: review", "status": "running",
             "lineage": {"parentThreadId": "main", "relationshipToParent": "subagent"}},
        ]}}));
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "projection": {"thread": {"id": "main"}, "subagents": [{
            "id": "node", "childThreadId": "child", "status": "running", "origin": "provider_native",
            "driver": "claudeAgent", "title": "Review", "prompt": "p",
            "workflow": {"name": "release-review", "phases": [{"index": 0, "title": "Read"}], "agents": [
                {"index": 0, "label": "A", "state": "running", "phaseIndex": 0},
                {"index": 1, "label": "B", "state": "completed", "phaseIndex": 0},
                {"index": 2, "label": "C", "state": "queued"},
            ]},
        }]}}));
        let r = resolve(&shell, "main", Some(&detail), true, true);
        let row = &r.active[0];
        assert_eq!(row.title, "release-review");
        let workflow = row.workflow.as_ref().unwrap();
        assert!(workflow.can_stop);
        let mut state = State::default();
        assert_eq!(row_height(row, &state), 32.);
        state.workflows_open.insert("child".into());
        // The row, the running phase open with its two agents, and the agent outside a phase.
        assert_eq!(row_height(row, &state), 32. + 32. + 2. * 32. + 32.);
        state.phases_open.insert(("child".into(), 0), false);
        assert_eq!(row_height(row, &state), 32. + 32. + 32.);
    }

    #[test]
    fn the_collapsed_row_rounds_its_time() {
        assert_eq!(compact_elapsed(42_000), "42s");
        assert_eq!(compact_elapsed(5 * 60_000), "5m");
        assert_eq!(compact_elapsed(90 * 60_000), "1.5h");
        assert_eq!(compact_elapsed(700 * 60_000), "11h");
    }
}
