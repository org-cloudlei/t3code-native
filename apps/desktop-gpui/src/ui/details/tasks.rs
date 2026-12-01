//! Agent tasks: `chat/ThreadDetailsTasks.tsx` over `findLatestTaskList` (`session-logic.ts`).
//! Collapsed, or in a short card, it keeps only the current step.

use crate::i18n::t;
use super::blocks::{SECTION_PADDING, Size, heading, section};
use crate::model::thread::ThreadDetail;
use crate::model::timeline::format_duration;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Pending,
    Running,
    Completed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub id: String,
    pub text: String,
    pub status: Status,
    pub duration_ms: Option<i64>,
}

/// The thread's latest `todo_list` plan with steps.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskList {
    pub steps: Vec<Step>,
}

impl TaskList {
    pub fn done(&self) -> usize {
        self.steps
            .iter()
            .filter(|s| s.status == Status::Completed)
            .count()
    }

    /// The running step, else the first pending one.
    pub fn current(&self) -> Option<&Step> {
        self.steps
            .iter()
            .find(|s| s.status == Status::Running)
            .or_else(|| self.steps.iter().find(|s| s.status == Status::Pending))
    }

    /// The steps the list shows: all of them expanded, else the current one.
    pub fn shown(&self, expanded: bool) -> Vec<&Step> {
        if expanded {
            self.steps.iter().collect()
        } else {
            self.current().into_iter().collect()
        }
    }
}

/// `findLatestTaskList`: snapshots do not load plans in run order, so the run ordinal decides
/// which list is newest.
pub fn latest(detail: &ThreadDetail) -> Option<TaskList> {
    let ordinal = |plan: &Value| {
        plan.get("runId")
            .and_then(Value::as_str)
            .and_then(|id| detail.run(id))
            .map_or(-1, |run| run.ordinal)
    };
    let mut latest: Option<&Value> = None;
    for plan in &detail.plans {
        if plan.get("kind").and_then(Value::as_str) != Some("todo_list")
            || plan.get("status").and_then(Value::as_str) == Some("superseded")
        {
            continue;
        }
        if latest.is_none_or(|l| ordinal(plan) >= ordinal(l)) {
            latest = Some(plan);
        }
    }
    let steps: Vec<Step> = latest?
        .get("steps")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|step| {
            Some(Step {
                id: step.get("id")?.as_str()?.to_owned(),
                text: step.get("text")?.as_str()?.to_owned(),
                status: match step.get("status")?.as_str()? {
                    "running" => Status::Running,
                    "completed" => Status::Completed,
                    _ => Status::Pending,
                },
                duration_ms: step.get("durationMs").and_then(Value::as_i64),
            })
        })
        .collect();
    (!steps.is_empty()).then_some(TaskList { steps })
}

/// `py-1` around 16px lines.
const ITEM_PADDING: f32 = 8.;
const LINE: f32 = 16.;
/// `max-h-48`.
const LIST_MAX: f32 = 192.;
/// `px-2.5` either side, the 14px icon and `gap-2`.
const ITEM_INSET: f32 = 20. + 14. + 8.;

/// The text column a step wraps in, given the row's width.
fn text_width(row_width: f32, duration: Option<&str>, window: &Window, cx: &App) -> f32 {
    let duration = duration.map_or(0., |d| measure(d, 10., window, cx) + 8.);
    (row_width - ITEM_INSET - duration).max(1.)
}

fn measure(text: &str, size: f32, window: &Window, cx: &App) -> f32 {
    let font = font(cx.theme().font_family.clone());
    let run = TextRun {
        len: text.len(),
        font,
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(SharedString::from(text.to_owned()), px(size), &[run], None)
            .width,
    )
}

/// How many 12px lines a step's text takes (`wrap-anywhere`).
fn lines(text: &str, width: f32, cx: &App) -> usize {
    let font = font(cx.theme().font_family.clone());
    let mut wrapper = cx.text_system().line_wrapper(font, px(12.));
    text.split('\n')
        .map(|line| {
            wrapper
                .wrap_line(
                    &[LineFragment::text(line)],
                    px(width),
                    IndentAdjustment::NoIndent,
                )
                .count()
                + 1
        })
        .sum()
}

/// The list's height: each shown step's lines, or "All done", up to `max-h-48`.
pub fn list_height(
    list: &TaskList,
    expanded: bool,
    row_width: f32,
    window: &Window,
    cx: &App,
) -> f32 {
    let shown = list.shown(expanded);
    if shown.is_empty() {
        return ITEM_PADDING + LINE;
    }
    let total: f32 = shown
        .iter()
        .map(|step| {
            let duration = step.duration_ms.map(format_duration);
            let width = text_width(row_width, duration.as_deref(), window, cx);
            ITEM_PADDING + LINE * lines(&step.text, width, cx) as f32
        })
        .sum();
    total.min(LIST_MAX)
}

/// The block at each density: the heading over a scrolling list, or one 24px line.
pub fn size(list_height: f32, compact: bool) -> Size {
    if compact {
        Size::fixed(SECTION_PADDING + 24.)
    } else {
        Size {
            fitting: SECTION_PADDING + super::blocks::HEADING,
            lists: list_height,
        }
    }
}

fn count(list: &TaskList, cx: &App) -> Div {
    let done = list.done();
    let all = done == list.steps.len();
    div()
        .flex_none()
        .tw_2xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(if all {
            crate::theme::extra(cx).success_foreground
        } else {
            cx.theme().muted_foreground
        })
        .child(format!("{done}/{}", list.steps.len()))
}

/// The block: compact keeps one line with the current step.
pub fn render(
    list: &TaskList,
    compact: bool,
    expanded: bool,
    list_height: f32,
    on_toggle: impl Fn(&mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if compact {
        let text = list
            .current()
            .map_or_else(|| t("All done"), |s| s.text.clone());
        return section(vec![
            h_flex()
                .h_6()
                .min_w_0()
                .px(px(10.))
                .gap_2()
                .tw_xs()
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(t("Tasks")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.foreground.opacity(0.8))
                        .child(text),
                )
                .child(count(list, cx))
                .into_any_element(),
        ])
        .into_any_element();
    }
    let (muted, foreground, accent) = (theme.muted_foreground, theme.foreground, theme.accent);
    // `Button variant="ghost-muted" size="micro"`: its chevron takes the button's color.
    let toggle = h_flex()
        .id("details-tasks-toggle")
        .h(px(20.))
        .px(px(6.))
        .gap(px(6.))
        .rounded(px(4.))
        .tw(11., 16.5)
        .font_weight(FontWeight::MEDIUM)
        .text_color(muted)
        .cursor_pointer()
        .hover(move |s| s.bg(accent).text_color(foreground))
        .on_click(move |_, _, cx| on_toggle(cx))
        .child(count(list, cx))
        .child(
            lucide(if expanded {
                Lucide::ChevronDown
            } else {
                Lucide::ChevronRight
            })
            .size_3()
            .mx(px(-2.)),
        );
    let steps = list.shown(expanded);
    let items: Vec<AnyElement> = if steps.is_empty() {
        vec![
            div()
                .px(px(10.))
                .py_1()
                .tw_xs()
                .text_color(muted.opacity(0.6))
                .child(t("All done"))
                .into_any_element(),
        ]
    } else {
        steps.into_iter().map(|step| item(step, cx)).collect()
    };
    section(vec![
        heading(t("Tasks"), Some(toggle.into_any_element()), cx),
        div()
            .id("details-tasks-list")
            .h(px(list_height))
            .overflow_y_scroll()
            .child(v_flex().children(items))
            .into_any_element(),
    ])
    .into_any_element()
}

fn item(step: &Step, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (glyph, icon_color, text_color) = match step.status {
        Status::Completed => (
            Lucide::Check,
            crate::ui::toast::success_color(),
            theme.muted_foreground.opacity(0.6),
        ),
        Status::Running => (
            Lucide::CircleDot,
            theme.primary,
            theme.foreground.opacity(0.9),
        ),
        Status::Pending => (
            Lucide::Circle,
            theme.muted_foreground.opacity(0.4),
            theme.muted_foreground,
        ),
    };
    h_flex()
        .items_start()
        .min_w_0()
        .gap_2()
        .px(px(10.))
        .py_1()
        .tw_xs()
        .child(
            div()
                .h_4()
                .flex_none()
                .flex()
                .items_center()
                .child(lucide(glyph).size(px(14.)).text_color(icon_color)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(text_color)
                .child(step.text.clone()),
        )
        .when_some(step.duration_ms, |row, ms| {
            row.child(
                div()
                    .flex_none()
                    .tw(10., 16.)
                    .text_color(theme.muted_foreground.opacity(0.5))
                    .child(format_duration(ms)),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Status, latest};
    use crate::model::thread::ThreadDetail;
    use serde_json::json;

    fn detail(plans: serde_json::Value) -> ThreadDetail {
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "projection": {
            "thread": {"id": "t"},
            "runs": [
                {"id": "r1", "status": "completed", "ordinal": 1},
                {"id": "r2", "status": "completed", "ordinal": 2},
            ],
            "plans": plans,
        }}));
        detail
    }

    #[test]
    fn the_latest_run_s_list_wins_and_superseded_or_empty_lists_do_not() {
        let step = |id: &str, status: &str| json!({"id": id, "text": id, "status": status});
        let d = detail(json!([
            {"id": "p2", "kind": "todo_list", "runId": "r2", "status": "active",
             "steps": [step("b", "running"), step("c", "pending")]},
            {"id": "p1", "kind": "todo_list", "runId": "r1", "status": "active",
             "steps": [step("a", "completed")]},
            {"id": "p3", "kind": "todo_list", "runId": "r2", "status": "superseded",
             "steps": [step("x", "pending")]},
            {"id": "p4", "kind": "proposed_plan", "runId": "r2", "status": "active", "markdown": ""},
        ]));
        let list = latest(&d).unwrap();
        assert_eq!(list.steps.len(), 2);
        assert_eq!(list.current().unwrap().id, "b");
        assert_eq!(list.done(), 0);
        assert_eq!(list.shown(false).len(), 1);
        let empty = detail(json!([{"id": "p", "kind": "todo_list", "runId": "r1",
            "status": "active", "steps": []}]));
        assert!(latest(&empty).is_none());
    }

    #[test]
    fn a_finished_list_has_no_current_step() {
        let d = detail(
            json!([{"id": "p", "kind": "todo_list", "runId": "r1", "status": "completed",
            "steps": [
                {"id": "a", "text": "Inspect package.json", "status": "completed", "durationMs": 1200},
                {"id": "b", "text": "Report completion", "status": "completed"},
            ]}]),
        );
        let list = latest(&d).unwrap();
        assert_eq!(list.done(), 2);
        assert!(list.current().is_none());
        assert!(list.shown(false).is_empty());
        assert_eq!(list.steps[0].status, Status::Completed);
        assert_eq!(list.steps[0].duration_ms, Some(1200));
    }
}
